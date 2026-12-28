use ::std::{sync::Arc, time::Duration};

use pingora::{prelude::RequestHeader, proxy::Session};
use rand::Rng;

use crate::proxy::ProxyContext;

/// Copies on their way at once, over all routes. A copy past this is dropped,
/// so a slow mirror never holds memory for long.
const IN_FLIGHT: usize = 256;

/// The client that sends copies of requests to mirror backends.
pub(super) struct Mirrors {
    /// `None` when the client could not be built; nothing is mirrored then.
    client: Option<reqwest::Client>,
    in_flight: Arc<tokio::sync::Semaphore>,
}

impl Mirrors {
    pub(super) fn new() -> Self {
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(5))
            .redirect(reqwest::redirect::Policy::none())
            .build();

        Self {
            client: client
                .inspect_err(|error| tracing::warn!(%error, "cannot build the mirror client"))
                .ok(),
            in_flight: Arc::new(tokio::sync::Semaphore::new(IN_FLIGHT)),
        }
    }
}

impl super::ProxyService {
    /// Sends a copy of the request, as it goes to the backend, to each mirror
    /// of the matched route, without waiting for the answers. Once per request,
    /// not per retry. A request with a body is copied only when KSBH buffered
    /// it. Mirrors that speak TLS are skipped.
    pub(super) fn send_mirrors(
        &self,
        session: &Session,
        upstream_request: &RequestHeader,
        ctx: &mut ProxyContext,
    ) {
        let Some(route) = ctx.matched_route.as_ref() else {
            return;
        };
        if route.filters.mirrors.is_empty() || ctx.mirrored {
            return;
        }
        ctx.mirrored = true;

        let Some(client) = &self.mirrors.client else {
            return;
        };
        let body = ctx
            .request
            .as_ref()
            .and_then(|request| request.body.clone());
        let downstream = &session.req_header().headers;
        let has_body = downstream.contains_key(http::header::TRANSFER_ENCODING)
            || downstream
                .get(http::header::CONTENT_LENGTH)
                .is_some_and(|length| length.as_bytes() != b"0");
        if has_body && body.is_none() {
            tracing::debug!("request body not buffered; not mirrored");
            return;
        }

        let mut headers = upstream_request.headers.clone();
        headers.remove(http::header::CONTENT_LENGTH);
        headers.remove(http::header::TRANSFER_ENCODING);
        let path = upstream_request
            .uri
            .path_and_query()
            .map_or("/", |path| path.as_str());

        for mirror in &route.filters.mirrors {
            let picked = rand::thread_rng().gen_range(0..mirror.denominator) < mirror.numerator;
            let Some(endpoint) = mirror.service.endpoint.as_ref() else {
                continue;
            };
            if !picked || mirror.service.tls.is_some() {
                continue;
            }
            let Ok(permit) = Arc::clone(&self.mirrors.in_flight).try_acquire_owned() else {
                tracing::debug!("too many mirrored requests on their way; one dropped");
                continue;
            };

            let request = client
                .request(
                    upstream_request.method.clone(),
                    format!("http://{}:{}{path}", endpoint.host, endpoint.port),
                )
                .headers(headers.clone())
                .body(body.clone().unwrap_or_default());

            tokio::spawn(async move {
                let _permit = permit;
                if let Err(error) = request.send().await {
                    tracing::debug!(%error, "mirrored request failed");
                }
            });
        }
    }
}
