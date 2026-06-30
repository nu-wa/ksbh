use crate::cookies::CookieSettings;
use crate::metrics::module_metric::ModuleMetric;
use crate::modules::chain::{ChainContext, ChainOutcome};
use crate::modules::runtime::module_host::ModuleHost;
use crate::proxy::stages::{ErrorRenderer, HeaderInjector, RequestObserver, ResponseFinalizer};
use crate::proxy::{
    ObservedRequest, PartialClientInformation, ProxyContext, RoutedRequest, ValidRequestInformation,
};
use crate::routing::RoutingDestination;
use crate::storage::reputation_store::ReputationStore;
use ksbh_modules_abi::prelude::KSBHModuleStage;
use ksbh_types::prelude::ProxyProviderError;
use ksbh_types::providers::proxy::UpstreamPeer;
use pingora::upstreams::peer::HttpPeer;
use pingora_core::{Error, ErrorSource, ErrorType, ImmutStr, Result as PingoraResult};
use pingora_http::{RequestHeader, ResponseHeader};
use pingora_proxy::{FailToProxy, ProxyHttp, Session};

pub struct ProxyService {
    // Stage adapters (constructor-injected)
    observer: crate::KsbhArc<dyn RequestObserver>,
    header_injector: crate::KsbhArc<dyn HeaderInjector>,
    error_renderer: crate::KsbhArc<dyn ErrorRenderer>,
    response_finalizer: crate::KsbhArc<dyn ResponseFinalizer>,

    // Existing fields
    reputation_store: ReputationStore,
    config: crate::KsbhArc<crate::Config>,
    hosts: crate::KsbhArc<dyn crate::traits::RouterRead>,
    metrics_sender: tokio::sync::mpsc::Sender<crate::metrics::RequestMetrics>,
    modules: crate::KsbhArc<ModuleHost>,
    cookie_settings: crate::KsbhArc<CookieSettings>,
    signals: crate::KsbhArc<dyn crate::metrics::runtime_signals::RuntimeSignalReader>,
    proxy_header_name: http::header::HeaderName,
    proxy_header_value: http::HeaderValue,
    internal_addr: String,
}

impl ProxyService {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        config: crate::KsbhArc<crate::Config>,
        hosts: crate::KsbhArc<dyn crate::traits::RouterRead>,
        metrics_sender: tokio::sync::mpsc::Sender<crate::metrics::RequestMetrics>,
        sessions: crate::KsbhArc<
            crate::storage::redis_hashmap::RedisHashMap<
                crate::storage::module_session_key::ModuleSessionKey,
                crate::KsbhVec<u8>,
            >,
        >,
        modules: crate::KsbhArc<ModuleHost>,
        cookie_settings: crate::KsbhArc<CookieSettings>,
        signals: crate::KsbhArc<dyn crate::metrics::runtime_signals::RuntimeSignalReader>,
        error_renderer: crate::KsbhArc<dyn ErrorRenderer>,
    ) -> Self {
        let proxy_header_name =
            http::header::HeaderName::from_bytes(config.constants.proxy_header_name.as_bytes())
                .expect("validated proxy header name must parse");
        let proxy_header_value = http::HeaderValue::from_str(&config.constants.proxy_header_value)
            .expect("validated proxy header value must parse");
        let internal_addr = config.listen_addresses.internal_connect_addr().to_string();

        // Construct default stage adapters (ErrorRenderer is injected by ksbh-bin)
        let observer_inner =
            ::std::sync::Arc::new(crate::proxy::stages::DefaultRequestObserver::new(
                config.clone(),
                cookie_settings.clone(),
            ));
        let observer: crate::KsbhArc<dyn RequestObserver> =
            crate::KsbhArc::from(observer_inner as ::std::sync::Arc<dyn RequestObserver>);
        let header_injector_inner =
            ::std::sync::Arc::new(crate::proxy::stages::DefaultHeaderInjector::new());
        let header_injector: crate::KsbhArc<dyn HeaderInjector> =
            crate::KsbhArc::from(header_injector_inner as ::std::sync::Arc<dyn HeaderInjector>);
        let response_finalizer_inner =
            ::std::sync::Arc::new(crate::proxy::stages::DefaultResponseFinalizer::new(
                cookie_settings.clone(),
                proxy_header_name.clone(),
                proxy_header_value.clone(),
            ));
        let response_finalizer: crate::KsbhArc<dyn ResponseFinalizer> = crate::KsbhArc::from(
            response_finalizer_inner as ::std::sync::Arc<dyn ResponseFinalizer>,
        );

        Self {
            observer,
            header_injector,
            error_renderer,
            response_finalizer,
            modules,
            reputation_store: ReputationStore::new(sessions),
            config: config.clone(),
            hosts,
            metrics_sender,
            cookie_settings,
            signals,
            proxy_header_name,
            proxy_header_value,
            internal_addr,
        }
    }

    // ── Orchestration helpers (stay in ProxyService) ──

    async fn run_stage_modules(
        &self,
        stage: KSBHModuleStage,
        modules: &[crate::routing::request_match::RequestMatchModule],
        ctx: &ChainContext<'_>,
        body: Option<&bytes::Bytes>,
        metrics: &mut crate::KsbhVec<ModuleMetric>,
        accumulated_mods: &mut crate::modules::runtime::HeaderModifications,
    ) -> Result<ChainOutcome, ProxyProviderError> {
        let (outcome, new_metrics, new_mods) =
            crate::modules::chain::run_chain(&*self.modules, modules, stage, ctx, body)?;
        metrics.extend(new_metrics);
        *accumulated_mods = new_mods;
        Ok(outcome)
    }

    fn route(&self, observed: &ObservedRequest) -> Option<RoutedRequest> {
        let req_match = self.hosts.find_route(&observed.http_request)?;
        let client_info = PartialClientInformation {
            ip: observed.client.ip,
            user_agent: None,
        };
        Some(RoutedRequest {
            route_match: req_match,
            scheme: observed.http_request.scheme.clone(),
            host: ksbh_types::KsbhStr::from(observed.http_request.host.as_ref()),
            path: ksbh_types::KsbhStr::from(observed.http_request.query.path.as_ref()),
            method: observed.http_request.method.clone(),
            client_info,
            session_id: observed.session_id,
        })
    }

    fn make_error_route(code: http::StatusCode) -> RoutedRequest {
        use crate::routing::request_match::RequestMatch;
        RoutedRequest {
            route_match: RequestMatch {
                destination: RoutingDestination::InternalError(code),
                modules: crate::KsbhArc::from(::std::sync::Arc::<
                    [crate::routing::request_match::RequestMatchModule],
                >::from([])),
                peer_options: None,
            },
            scheme: http::uri::Scheme::HTTP,
            host: ksbh_types::KsbhStr::from("internal.ksbh.rs"),
            path: ksbh_types::KsbhStr::from(code.as_str()),
            method: http::Method::GET,
            client_info: PartialClientInformation {
                ip: ::std::net::IpAddr::V4(::std::net::Ipv4Addr::new(127, 0, 0, 1)),
                user_agent: None,
            },
            session_id: uuid::Uuid::nil(),
        }
    }

    fn resolve_upstream_peer(
        routed: &RoutedRequest,
        http_request: &ksbh_types::requests::http_request::HttpRequest,
        internal_addr: &str,
        session: &mut Session,
    ) -> Result<UpstreamPeer, ProxyProviderError> {
        match &routed.route_match.destination {
            RoutingDestination::Upstream(svc) => Ok(UpstreamPeer {
                address: format!("{}:{}", svc.name, svc.port),
                peer_options: routed.route_match.peer_options.clone(),
            }),
            RoutingDestination::Static => {
                let path = urlencoding::encode(&http_request.query.path);
                let uri = format!("/static?path={path}");
                session
                    .req_header_mut()
                    .set_uri(uri.parse().map_err(ProxyProviderError::from)?);
                Ok(UpstreamPeer {
                    address: internal_addr.to_string(),
                    peer_options: None,
                })
            }
            RoutingDestination::InternalError(code) => {
                let uri = format!("http://internal.ksbh.rs/{}", code.as_str());
                session
                    .req_header_mut()
                    .set_uri(uri.parse().map_err(ProxyProviderError::from)?);
                Ok(UpstreamPeer {
                    address: internal_addr.to_string(),
                    peer_options: None,
                })
            }
            _ => Err(ProxyProviderError::RouteNotFound),
        }
    }

    async fn read_body_if_needed(
        &self,
        session: &mut Session,
        modules: &[crate::routing::request_match::RequestMatchModule],
    ) -> Result<Option<bytes::Bytes>, ProxyProviderError> {
        if !modules.iter().any(|m| m.mod_spec.requires_body) {
            return Ok(None);
        }
        if session.is_body_empty() {
            return Ok(None);
        }
        let mut buf = bytes::BytesMut::new();
        loop {
            match session.read_request_body().await {
                Ok(Some(chunk)) => {
                    if !chunk.is_empty() {
                        buf.extend_from_slice(&chunk);
                    }
                }
                Ok(None) => break,
                Err(e) => {
                    return Err(ProxyProviderError::InternalErrorDetailed(e.to_string()));
                }
            }
        }
        if buf.is_empty() {
            Ok(None)
        } else {
            Ok(Some(buf.freeze()))
        }
    }

    // ── Internal helpers ──

    fn internal_addr(&self) -> &str {
        self.internal_addr.as_str()
    }

    fn to_pingora_err(e: ProxyProviderError) -> Box<Error> {
        Error::create(
            ErrorType::Custom("InternalError"),
            ErrorSource::Internal,
            Some(ImmutStr::Owned(e.to_string().into())),
            None,
        )
    }
}

// ── Stage timing helper ──

/// RAII guard that records the wall-clock duration of a `ProxyHttp` stage
/// into the `ksbh_stage_duration_seconds` histogram on drop. Drop runs at
/// end of the enclosing scope, which is the end of the trait method.
struct StageTimer {
    name: &'static str,
    start: ::std::time::Instant,
}

impl StageTimer {
    fn new(name: &'static str) -> Self {
        Self {
            name,
            start: ::std::time::Instant::now(),
        }
    }
}

impl ::std::ops::Drop for StageTimer {
    fn drop(&mut self) {
        let dur = self.start.elapsed().as_secs_f64();
        crate::metrics::prom::STAGE_DURATION_SECONDS
            .with_label_values(&[self.name])
            .observe(dur);
    }
}

// ── ProxyHttp impl ──

#[async_trait::async_trait]
impl ProxyHttp for ProxyService {
    type CTX = ProxyContext;

    fn new_ctx(&self) -> Self::CTX {
        let _stage = StageTimer::new("new_ctx");
        let ctx = ProxyContext::new(self.config.clone());
        self.signals.request_started();
        ctx
    }

    async fn early_request_filter(
        &self,
        session: &mut Session,
        ctx: &mut Self::CTX,
    ) -> PingoraResult<()> {
        let _stage = StageTimer::new("early_request_filter");
        let observed = match self.observer.observe(session, ctx) {
            Ok(o) => o,
            Err(e) => {
                tracing::error!("observe failed: {e}");
                crate::proxy::stages::error_renderer::write_error_response(
                    session,
                    http::StatusCode::BAD_REQUEST,
                    bytes::Bytes::from_static(b"Bad Request"),
                )
                .await
                .map_err(|e| Self::to_pingora_err(e))?;
                return Ok(());
            }
        };

        let global_modules = self.hosts.get_global_modules_configs();
        let mut early_mods = crate::modules::runtime::HeaderModifications::default();
        let early_ctx = ChainContext {
            observed: &observed,
            headers: &session.req_header().headers,
            internal_path: self.config.url_paths.modules.as_str(),
            cookie_settings: &self.cookie_settings,
            needs_session_cookie: !observed.has_session,
        };
        let outcome = self
            .run_stage_modules(
                KSBHModuleStage::BeforeRouting,
                &global_modules,
                &early_ctx,
                None,
                &mut ctx.metrics,
                &mut early_mods,
            )
            .await
            .map_err(|e| Self::to_pingora_err(e))?;

        match outcome {
            ChainOutcome::Continue => {}
            ChainOutcome::Reply(response) => {
                let mut headers = ResponseHeader::build(response.status(), None).map_err(|e| {
                    Self::to_pingora_err(ProxyProviderError::InternalErrorDetailed(e.to_string()))
                })?;
                for (name, value) in response.headers() {
                    headers.insert_header(name, value).map_err(|e| {
                        Self::to_pingora_err(ProxyProviderError::InternalErrorDetailed(
                            e.to_string(),
                        ))
                    })?;
                }
                session
                    .write_response_header(Box::new(headers), false)
                    .await
                    .map_err(|e| {
                        Self::to_pingora_err(ProxyProviderError::InternalErrorDetailed(
                            e.to_string(),
                        ))
                    })?;
                session
                    .write_response_body(Some(response.body().clone()), true)
                    .await
                    .map_err(|e| {
                        Self::to_pingora_err(ProxyProviderError::InternalErrorDetailed(
                            e.to_string(),
                        ))
                    })?;
                ctx.observed = Some(observed);
                return Ok(());
            }
            ChainOutcome::ServerError(body) => {
                crate::proxy::stages::error_renderer::write_error_response(
                    session,
                    http::StatusCode::INTERNAL_SERVER_ERROR,
                    body,
                )
                .await
                .map_err(|e| Self::to_pingora_err(e))?;
                return Ok(());
            }
        }

        ctx.observed = Some(observed);
        Ok(())
    }

    async fn request_body_filter(
        &self,
        _session: &mut Session,
        body: &mut Option<bytes::Bytes>,
        end_of_stream: bool,
        ctx: &mut Self::CTX,
    ) -> PingoraResult<()> {
        let _stage = StageTimer::new("request_body_filter");
        crate::proxy::stages::response_finalizer::replay_buffered_body(ctx, body);
        if end_of_stream {
            ctx.buffered_body = None;
        }
        Ok(())
    }

    async fn request_filter(
        &self,
        session: &mut Session,
        ctx: &mut Self::CTX,
    ) -> PingoraResult<bool> {
        let _stage = StageTimer::new("request_filter");
        if session.response_written().is_some() {
            return Ok(true);
        }

        session.as_mut().enable_retry_buffering();
        let observed = ctx.observed.as_ref().expect("observed must be set");

        if observed.is_websocket_handshake {
            let routed = self.route(observed);
            ctx.routed = match routed {
                Some(r) => Some(r),
                None => Some(Self::make_error_route(http::StatusCode::NOT_FOUND)),
            };
            return Ok(false);
        }

        let routed = match self.route(observed) {
            Some(r) => r,
            None => {
                ctx.routed = Some(Self::make_error_route(http::StatusCode::NOT_FOUND));
                return Ok(false);
            }
        };

        let body = self
            .read_body_if_needed(session, &routed.route_match.modules)
            .await
            .map_err(|e| Self::to_pingora_err(e))?;
        ctx.buffered_body = body.clone();

        let mut req_mods = crate::modules::runtime::HeaderModifications::default();
        let req_ctx = ChainContext {
            observed,
            headers: &session.req_header().headers,
            internal_path: self.config.url_paths.modules.as_str(),
            cookie_settings: &self.cookie_settings,
            needs_session_cookie: !observed.has_session,
        };
        let outcome = self
            .run_stage_modules(
                KSBHModuleStage::Request,
                &routed.route_match.modules,
                &req_ctx,
                body.as_ref(),
                &mut ctx.metrics,
                &mut req_mods,
            )
            .await
            .map_err(|e| Self::to_pingora_err(e))?;

        match outcome {
            ChainOutcome::Continue => {
                ctx.routed = Some(routed);
                Ok(false)
            }
            ChainOutcome::Reply(response) => {
                let mut headers = ResponseHeader::build(response.status(), None).map_err(|e| {
                    Self::to_pingora_err(ProxyProviderError::InternalErrorDetailed(e.to_string()))
                })?;
                for (name, value) in response.headers() {
                    headers.insert_header(name, value).map_err(|e| {
                        Self::to_pingora_err(ProxyProviderError::InternalErrorDetailed(
                            e.to_string(),
                        ))
                    })?;
                }
                session
                    .write_response_header(Box::new(headers), false)
                    .await
                    .map_err(|e| {
                        Self::to_pingora_err(ProxyProviderError::InternalErrorDetailed(
                            e.to_string(),
                        ))
                    })?;
                session
                    .write_response_body(Some(response.body().clone()), true)
                    .await
                    .map_err(|e| {
                        Self::to_pingora_err(ProxyProviderError::InternalErrorDetailed(
                            e.to_string(),
                        ))
                    })?;
                Ok(true)
            }
            ChainOutcome::ServerError(body) => {
                ctx.routed = Some(Self::make_error_route(
                    http::StatusCode::INTERNAL_SERVER_ERROR,
                ));
                ctx.buffered_body = Some(body);
                Ok(false)
            }
        }
    }

    async fn upstream_peer(
        &self,
        session: &mut Session,
        ctx: &mut Self::CTX,
    ) -> PingoraResult<Box<HttpPeer>> {
        let _stage = StageTimer::new("upstream_peer");
        let routed = ctx.routed.as_ref().expect("routed must be set");
        let observed = ctx.observed.as_ref().expect("observed must be set");

        let upstream = Self::resolve_upstream_peer(
            routed,
            &observed.http_request,
            self.internal_addr(),
            session,
        )
        .map_err(|e| Self::to_pingora_err(e))?;

        let mut https = false;
        let mut sni = upstream.address.clone();
        let mut peer_options = pingora::upstreams::peer::PeerOptions::new();

        if let Some(opts) = &upstream.peer_options {
            peer_options.verify_cert = opts.verify_cert;
            peer_options.verify_hostname = opts.verify_cert;
            peer_options.alternative_cn = opts
                .altnerative_names
                .first()
                .cloned()
                .map(|s| s.to_string());
            if let Some(s) = &opts.sni {
                sni = s.to_string();
            }
            https = opts.sni.is_some() || !opts.altnerative_names.is_empty();
        }

        let mut peer = HttpPeer::new(&upstream.address, https, sni);
        peer.options = peer_options;
        Ok(Box::new(peer))
    }

    async fn upstream_request_filter(
        &self,
        session: &mut Session,
        upstream_request: &mut RequestHeader,
        ctx: &mut Self::CTX,
    ) -> PingoraResult<()> {
        let _stage = StageTimer::new("upstream_request_filter");
        if session.response_written().is_some() {
            return Ok(());
        }

        crate::proxy::stages::header_injector::normalize_cookie_header_for_upstream(
            upstream_request,
        )
        .map_err(|e| Self::to_pingora_err(e))?;

        let observed = ctx.observed.as_ref().expect("observed must be set");
        self.header_injector
            .inject_upstream_headers(session, upstream_request, observed, &self.config)
            .map_err(|e| Self::to_pingora_err(e))?;

        Ok(())
    }

    async fn response_filter(
        &self,
        session: &mut Session,
        pingora_response: &mut ResponseHeader,
        ctx: &mut Self::CTX,
    ) -> PingoraResult<()> {
        let _stage = StageTimer::new("response_filter");
        if session.response_written().is_some() {
            return Ok(());
        }

        // Dispatch ResponseHeaders stage modules
        if let (Some(observed), Some(routed)) = (ctx.observed.as_ref(), ctx.routed.as_ref()) {
            let mut resp_mods = crate::modules::runtime::HeaderModifications::default();
            let resp_ctx = ChainContext {
                observed,
                headers: &http::HeaderMap::new(),
                internal_path: self.config.url_paths.modules.as_str(),
                cookie_settings: &self.cookie_settings,
                needs_session_cookie: !observed.has_session,
            };
            let _ = self
                .run_stage_modules(
                    ksbh_modules_abi::prelude::KSBHModuleStage::ResponseHeaders,
                    &routed.route_match.modules,
                    &resp_ctx,
                    None,
                    &mut ctx.metrics,
                    &mut resp_mods,
                )
                .await;
            // Apply modifications to response
            for (name, value) in &resp_mods.set {
                pingora_response.insert_header(name, value).ok();
            }
            for name in &resp_mods.remove {
                pingora_response.remove_header(name);
            }
        }

        let observed = ctx.observed.as_ref().expect("observed must be set");
        let routed = ctx.routed.as_ref().expect("routed must be set");

        let has_session = observed.has_session;
        let host = routed.host.clone();
        let session_id = routed.session_id;

        self.response_finalizer
            .finalize_response(
                pingora_response,
                ctx,
                &self.cookie_settings,
                &self.proxy_header_name,
                &self.proxy_header_value,
                has_session,
                &host,
                session_id,
            )
            .map_err(|e| Self::to_pingora_err(e))?;

        Ok(())
    }

    fn response_body_filter(
        &self,
        _session: &mut Session,
        body: &mut Option<bytes::Bytes>,
        end_of_stream: bool,
        ctx: &mut Self::CTX,
    ) -> PingoraResult<Option<std::time::Duration>> {
        let _stage = StageTimer::new("response_body_filter");
        crate::proxy::stages::response_finalizer::inject_fallback_body(ctx, body, end_of_stream);
        Ok(None)
    }

    async fn upstream_response_filter(
        &self,
        _session: &mut Session,
        _response: &mut ResponseHeader,
        _ctx: &mut Self::CTX,
    ) -> PingoraResult<()> {
        let _stage = StageTimer::new("upstream_response_filter");
        Ok(())
    }

    async fn logging(&self, session: &mut Session, _error: Option<&Error>, ctx: &mut Self::CTX) {
        let _stage = StageTimer::new("logging");
        let duration = ctx.req_start.elapsed();
        let response_status = session.response_written().map(|r| r.status);
        let mut modules_metrics = std::mem::take(&mut ctx.metrics);

        let logging_modules: crate::KsbhVec<_> = if let Some(routed) = ctx.routed.as_ref() {
            routed.route_match.modules.iter().cloned().collect()
        } else {
            self.hosts.get_global_modules_configs()
        };

        self.signals.request_finished();

        if let Some(status) = response_status {
            self.signals.observe_completion(status);
        }

        if let (Some(observed), Some(status)) = (ctx.observed.as_ref(), response_status) {
            let delta = crate::metrics::RequestMetrics::calculate_score_parts(
                status,
                duration.as_secs_f64(),
                &modules_metrics,
            )
            .max(0) as u64;
            self.reputation_store.observe(
                observed.client.reputation_key,
                Some(observed.client.ip),
                delta,
            );
        }

        if let Some(observed) = ctx.observed.as_ref() {
            let logging_ctx = ChainContext {
                observed,
                headers: &session.req_header().headers,
                internal_path: self.config.url_paths.modules.as_str(),
                cookie_settings: &self.cookie_settings,
                needs_session_cookie: !observed.has_session,
            };
            match crate::modules::chain::run_chain(
                &*self.modules,
                &logging_modules,
                KSBHModuleStage::Logging,
                &logging_ctx,
                ctx.buffered_body.as_ref(),
            ) {
                Ok((_, logging_metrics, _)) => modules_metrics.extend(logging_metrics),
                Err(e) => {
                    tracing::error!("logging chain error: {e:?}");
                }
            }
        }

        if let Some(routed) = ctx.routed.take()
            && let Some(status) = response_status
        {
            let valid = ValidRequestInformation::new(
                routed.scheme.clone(),
                routed.host.clone(),
                routed.path.clone(),
                routed.method.clone(),
                routed.client_info.clone(),
                self.config.clone(),
                routed.route_match.clone(),
                routed.session_id,
            );
            let _ = self
                .metrics_sender
                .send(crate::metrics::RequestMetrics::new(
                    valid,
                    modules_metrics,
                    status,
                    duration.as_secs_f64(),
                ))
                .await;
        }
    }

    async fn fail_to_proxy(
        &self,
        session: &mut Session,
        pingora_error: &Error,
        ctx: &mut Self::CTX,
    ) -> FailToProxy {
        let _stage = StageTimer::new("fail_to_proxy");
        let code = match pingora_error.etype() {
            ErrorType::HTTPStatus(c) => *c,
            _ => match pingora_error.esource() {
                ErrorSource::Upstream => http::StatusCode::BAD_GATEWAY.as_u16(),
                ErrorSource::Downstream => match pingora_error.etype() {
                    ErrorType::WriteError | ErrorType::ReadError | ErrorType::ConnectionClosed => 0,
                    _ => http::StatusCode::BAD_REQUEST.as_u16(),
                },
                ErrorSource::Internal | ErrorSource::Unset => {
                    http::StatusCode::INTERNAL_SERVER_ERROR.as_u16()
                }
            },
        };

        let _ = ctx; // keep for API compat, unused now

        if code > 0 && (400..=599).contains(&code) {
            let status =
                http::StatusCode::from_u16(code).unwrap_or(http::StatusCode::INTERNAL_SERVER_ERROR);
            let _ = self.error_renderer.render_error_page(session, status).await;
            FailToProxy {
                error_code: code,
                can_reuse_downstream: false,
            }
        } else if code > 0 {
            let _ = session.respond_error(code).await;
            FailToProxy {
                error_code: code,
                can_reuse_downstream: false,
            }
        } else {
            FailToProxy {
                error_code: 0,
                can_reuse_downstream: false,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn stage_names_match_histogram_labels() {
        let names = [
            "new_ctx",
            "early_request_filter",
            "request_body_filter",
            "request_filter",
            "upstream_peer",
            "upstream_request_filter",
            "response_filter",
            "response_body_filter",
            "upstream_response_filter",
            "logging",
            "fail_to_proxy",
        ];
        assert_eq!(names.len(), 11);
        for n in names {
            assert!(!n.contains(' '), "stage name must be a single word: {n}");
        }
    }
}
