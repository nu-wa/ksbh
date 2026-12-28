//! The core proxy logic for ksbh. Implements [pingora's HttpProxy trait](`pingora::HttpProxy`).

use ::std::sync::Arc;

use pingora::{
    modules::http::compression::ResponseCompression,
    prelude::{HttpPeer, RequestHeader, ResponseHeader, Result as PingoraResult},
    proxy::{ProxyHttp, Session},
};

use crate::{
    clients::Clients,
    configuration::Configuration,
    metrics::StageTimer,
    modules::wasm::ModuleRuntime,
    proxy::{ProxyContext, ProxyError, in_flight::InFlightRequests},
    routing::SubjectAltNameMatched,
    runtime::Snapshot,
};

pub(super) mod apply_cookie;
pub(super) mod buffer_request_body;
mod failure;
mod https_redirect;
mod logging;
mod mirror;
mod redirect;
mod request;
pub(super) mod run_modules;
pub(super) mod serve_static;
mod static_resolution;
mod static_validators;
mod upstream;
pub(super) mod write_direct_response;

pub struct ProxyServiceArgs {
    pub config: Arc<Configuration>,
    pub module_runtime: Arc<ModuleRuntime>,
    pub snapshots: Snapshot,
    pub clients: Arc<Clients>,
    pub in_flight: InFlightRequests,
    pub recorder: crate::metrics::Recorder,
}

pub struct ProxyService {
    module_runtime: Arc<ModuleRuntime>,
    config: Arc<Configuration>,
    snapshots: Snapshot,
    clients: Arc<Clients>,
    in_flight: InFlightRequests,
    recorder: crate::metrics::Recorder,
    open_bodies: super::open_body::OpenBodies,
    mirrors: mirror::Mirrors,
}

::tokio::task_local! {
    /// When the current HTTP/2 request last received body bytes. `None` once the body is complete
    /// or a response has started. The listener cancels a request that stays `Some` for too long.
    pub static BODY_WAIT: ::std::cell::Cell<Option<tokio::time::Instant>>;
    /// Set once the current HTTP/1 request's headers are complete.
    pub static HEADERS_READ: ::std::cell::Cell<bool>;
}

/// Records when the HTTP/2 request last received body bytes, or `None` to stop watching it. HTTP/1
/// requests are not watched, so there is nothing to record for them.
pub(super) fn watch_body(last_bytes: Option<tokio::time::Instant>) {
    #[expect(
        clippy::let_underscore_must_use,
        reason = "only HTTP/2 requests are watched"
    )]
    let _ = BODY_WAIT.try_with(|wait| wait.set(last_bytes));
}

/// Turns compression off for responses it would break: a byte range refers to the uncompressed
/// body, and event streams and gRPC messages must reach the client as they are sent. Call it before
/// the response header is written.
fn leave_uncompressed(session: &mut Session, response: &ResponseHeader) {
    let content_type = response
        .headers
        .get(http::header::CONTENT_TYPE)
        .map(|value| value.as_bytes())
        .unwrap_or_default();
    let unsuitable = response.status == http::StatusCode::PARTIAL_CONTENT
        || response.headers.contains_key(http::header::CONTENT_RANGE)
        || content_type.starts_with(b"text/event-stream")
        || content_type.starts_with(b"application/grpc");
    if unsuitable
        && let Some(compression) = session
            .downstream_modules_ctx
            .get_mut::<ResponseCompression>()
    {
        compression.adjust_level(0);
    }
}

impl ProxyService {
    pub fn new(args: ProxyServiceArgs) -> Self {
        Self {
            config: args.config.clone(),
            snapshots: args.snapshots,
            module_runtime: args.module_runtime,
            clients: args.clients,
            in_flight: args.in_flight,
            recorder: args.recorder,
            open_bodies: Default::default(),
            mirrors: mirror::Mirrors::new(),
        }
    }

    fn apply_module_failure_policy(
        &self,
        module: &crate::routing::ConfiguredModule,
        event: &ksbh_modules_runtime::prelude::ModuleEvent,
        error: ProxyError,
    ) -> Result<(), ProxyError> {
        let policy = module
            .failure_policy
            .unwrap_or(self.config.wasm.failure_policy);

        match policy {
            crate::configuration::ModuleFailurePolicy::FailClosed => Err(error),
            crate::configuration::ModuleFailurePolicy::FailOpen => {
                tracing::warn!(
                    module_name = module.name,
                    mod_type = module.mod_type,
                    ?event,
                    ?error,
                    "module failed; continuing because failure policy is fail-open"
                );

                Ok(())
            }
        }
    }
}

#[async_trait::async_trait]
impl ProxyHttp for ProxyService {
    type CTX = ProxyContext;

    fn new_ctx(&self) -> Self::CTX {
        let snapshot = self.snapshots.load_full();

        ProxyContext::new(snapshot, self.in_flight.enter())
    }

    async fn early_request_filter(
        &self,
        session: &mut Session,
        ctx: &mut Self::CTX,
    ) -> PingoraResult<()> {
        // Tells the HTTP/1 header deadline in the listener that the headers arrived.
        #[expect(
            clippy::let_underscore_must_use,
            reason = "there is no deadline to stop on an HTTP/2 stream"
        )]
        let _ = HEADERS_READ.try_with(|read| read.set(true));
        // Pingora never gives up on a client that stops reading, which holds the response in
        // memory for as long as the client likes. This is per write, not per response.
        session
            .as_downstream_mut()
            .set_write_timeout(Some(self.config.proxy.client_write_timeout));
        self.early_request(session, ctx).await
    }

    async fn response_filter(
        &self,
        _session: &mut Session,
        response: &mut ResponseHeader,
        ctx: &mut Self::CTX,
    ) -> PingoraResult<()> {
        let _stage_timer = StageTimer::new("response_filter", ctx.req_id);

        leave_uncompressed(_session, response);

        if !response.status.is_informational() {
            self.run_response_modules(ctx, response).await?;
        }
        self.apply_cookie(ctx, response)?;

        // An interim response such as 100 Continue is not the answer the client is owed.
        if !response.status.is_informational() || response.status == 101 {
            ctx.open_body = None;
            watch_body(None);
        }

        Ok(())
    }
    async fn request_filter(
        &self,
        session: &mut Session,
        ctx: &mut Self::CTX,
    ) -> PingoraResult<bool> {
        self.matched_request(session, ctx).await
    }

    async fn upstream_peer(
        &self,
        _session: &mut Session,
        ctx: &mut Self::CTX,
    ) -> PingoraResult<Box<HttpPeer>> {
        self.select_peer(_session, ctx).await
    }

    async fn upstream_request_filter(
        &self,
        session: &mut Session,
        upstream_request: &mut RequestHeader,
        ctx: &mut Self::CTX,
    ) -> PingoraResult<()> {
        self.prepare_upstream_request(session, upstream_request, ctx)
            .await
    }

    async fn fail_to_proxy(
        &self,
        session: &mut Session,
        pingora_error: &pingora::Error,
        ctx: &mut Self::CTX,
    ) -> pingora::proxy::FailToProxy {
        self.render_failure(session, pingora_error, ctx).await
    }

    async fn logging(
        &self,
        session: &mut Session,
        pingora_error: Option<&pingora::prelude::Error>,
        ctx: &mut Self::CTX,
    ) {
        self.record_request(session, pingora_error, ctx).await
    }

    async fn request_body_filter(
        &self,
        _session: &mut Session,
        body: &mut Option<bytes::Bytes>,
        end_of_stream: bool,
        ctx: &mut Self::CTX,
    ) -> PingoraResult<()> {
        if end_of_stream {
            ctx.open_body = None;
        }
        let waiting = (!end_of_stream).then(tokio::time::Instant::now);
        #[expect(
            clippy::let_underscore_must_use,
            reason = "only HTTP/2 requests are watched"
        )]
        let _ = BODY_WAIT.try_with(|wait| {
            // A response that already started stays unwatched.
            if wait.get().is_some() {
                wait.set(waiting);
            }
        });

        if let Some(buffered) = ctx
            .request
            .as_ref()
            .and_then(|request| request.body.clone())
        {
            *body = Some(buffered);
        }

        Ok(())
    }

    fn fail_to_connect(
        &self,
        session: &mut Session,
        _peer: &HttpPeer,
        ctx: &mut Self::CTX,
        mut error: Box<pingora::Error>,
    ) -> Box<pingora::Error> {
        if let Some(selected) = &ctx.selected_upstream {
            selected.service.observe_failure(&selected.backend);
        }

        // Up to `upstream_retries` more attempts, each selecting a backend again.
        error.set_retry(session.req_header().method.is_idempotent());

        error
    }

    async fn connected_to_upstream(
        &self,
        _session: &mut Session,
        _reused: bool,
        _peer: &HttpPeer,
        #[cfg(unix)] _fd: ::std::os::unix::io::RawFd,
        #[cfg(windows)] _sock: ::std::os::windows::io::RawSocket,
        digest: Option<&pingora::protocols::Digest>,
        ctx: &mut Self::CTX,
    ) -> PingoraResult<()> {
        let checks_names = ctx
            .selected_upstream
            .as_ref()
            .is_some_and(|selected| selected.service.san_check.is_some());
        let matched = digest
            .and_then(|digest| digest.ssl_digest.as_ref())
            .and_then(|ssl| ssl.extension.get::<SubjectAltNameMatched>())
            .is_some();
        if checks_names && !matched {
            return Err(pingora_core::Error::explain(
                pingora_core::ErrorType::HTTPStatus(502),
                "the backend certificate holds none of the wanted subject alt names",
            )
            .into_up());
        }
        Ok(())
    }

    async fn upstream_response_filter(
        &self,
        session: &mut Session,
        upstream_response: &mut ResponseHeader,
        ctx: &mut Self::CTX,
    ) -> PingoraResult<()> {
        // A backend that switches protocols unasked would turn the connection into a raw pipe.
        if upstream_response.status == http::StatusCode::SWITCHING_PROTOCOLS
            && !session.is_upgrade_req()
        {
            return Err(pingora_core::Error::explain(
                pingora_core::ErrorType::HTTPStatus(502),
                "backend switched protocols for a request that did not ask for it",
            )
            .into_up());
        }

        if let Some(selected) = &ctx.selected_upstream {
            selected.service.observe_success(&selected.backend);
        }

        if ctx.not_found {
            upstream_response.set_status(http::StatusCode::NOT_FOUND)?;
        }

        if let Some(route) = &ctx.matched_route {
            let origin = session
                .req_header()
                .headers
                .get(http::header::ORIGIN)
                .and_then(|origin| origin.to_str().ok());
            if let Some((cors, origin)) = route.filters.cors.as_ref().zip(origin)
                && cors.allows(origin)
            {
                for (name, value) in cors.response_headers(origin) {
                    upstream_response.append_header(name, value)?;
                }
            }

            let edits = &route.filters.response_headers;
            for name in &edits.remove {
                upstream_response.remove_header(name);
            }
            for (name, value) in &edits.set {
                upstream_response.insert_header(name.clone(), value.clone())?;
            }
            for (name, value) in &edits.add {
                upstream_response.append_header(name.clone(), value.clone())?;
            }
        }

        Ok(())
    }

    fn error_while_proxy(
        &self,
        peer: &HttpPeer,
        session: &mut Session,
        error: Box<pingora::Error>,
        ctx: &mut Self::CTX,
        client_reused: bool,
    ) -> Box<pingora::Error> {
        // Any upstream transport failure during the response counts.
        // An HTTP status is a response, not a transport failure.
        if error.esource() == &pingora::ErrorSource::Upstream
            && !matches!(error.etype(), pingora::ErrorType::HTTPStatus(_))
            && let Some(selected) = &ctx.selected_upstream
        {
            selected.service.observe_failure(&selected.backend);
        }

        let mut error = error.more_context(format!("Peer: {peer}"));

        if !session.req_header().method.is_idempotent() || session.as_ref().retry_buffer_truncated()
        {
            error.set_retry(false);
        } else {
            error.retry.decide_reuse(client_reused);
        }

        error
    }
}
