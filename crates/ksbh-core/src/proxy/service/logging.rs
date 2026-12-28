use pingora::proxy::Session;

use crate::{
    clients::Response,
    metrics::{ModuleOutcome, RequestMetric, StageTimer, recorder::Request},
    proxy::ProxyContext,
};

impl super::ProxyService {
    pub(super) async fn record_request(
        &self,
        session: &mut Session,
        pingora_error: Option<&pingora::prelude::Error>,
        ctx: &mut ProxyContext,
    ) {
        use pingora::ErrorSource;

        use crate::{
            metrics::{RequestErrorSource, RequestTarget},
            routing::RouteTarget,
        };

        let _stage_timer = StageTimer::new("logging", ctx.req_id);
        let request_metric = RequestMetric {
            req_id: ctx.req_id,
            duration: ctx.req_start.elapsed(),
            status: ctx
                .status_before_grpc
                .or_else(|| Some(session.response_written()?.status)),
            method: ctx.request.as_ref().map(|req| req.method.clone()),
            // A request that was rejected before it was parsed is logged with the peer address.
            client_ip: ctx
                .request
                .as_ref()
                .map(|req| req.client.address)
                .or_else(|| {
                    let address = session.client_addr()?.as_inet()?;
                    Some(address.ip())
                }),
            target: match &ctx.matched_route {
                None => RequestTarget::Unmatched,
                Some(m) => match &m.target {
                    RouteTarget::Service(_) | RouteTarget::Weighted(_) => RequestTarget::Service,
                    RouteTarget::Static { .. } => RequestTarget::Static,
                },
            },
            modules: ::std::mem::take(&mut ctx.metrics),
            error: pingora_error.map(|p_err| match p_err.esource() {
                ErrorSource::Upstream => RequestErrorSource::Upstream,
                ErrorSource::Downstream => RequestErrorSource::Downstream,
                ErrorSource::Internal => RequestErrorSource::Internal,
                ErrorSource::Unset => RequestErrorSource::Unknown,
            }),
        };

        let status = request_metric.status;
        let module_responded = request_metric
            .modules
            .iter()
            .any(|module| module.outcome == ModuleOutcome::Respond);
        let (host, path) = ctx
            .request
            .as_ref()
            .map_or(("", ""), |req| (req.host(), req.path_and_query.as_str()));
        // The text is only copied when the request line will be logged.
        let logged = tracing::enabled!(
            target: "ksbh_core::proxy::service::logging",
            tracing::Level::INFO
        );
        self.recorder.record(Request {
            host: if logged {
                host.to_string()
            } else {
                String::new()
            },
            path: if logged {
                path.to_string()
            } else {
                String::new()
            },
            user_agent: if logged {
                session
                    .req_header()
                    .headers
                    .get(http::header::USER_AGENT)
                    .map_or_else(String::new, |value| {
                        String::from_utf8_lossy(value.as_bytes()).into_owned()
                    })
            } else {
                String::new()
            },
            pingora_error: pingora_error.map(|error| format!("{error:?}")),
            metric: request_metric,
        });

        if let (Some(request), Some(status)) = (&ctx.request, status) {
            let response = match status.as_u16() {
                400.. if module_responded => Response::Blocked,
                404 | 410 => Response::Missing,
                400..500 => Response::ClientError,
                500.. => Response::ServerError,
                _ => Response::Success,
            };
            self.clients.request_finished(
                &request.client.keys,
                response,
                request.path_and_query.path(),
                ::std::time::Instant::now(),
            );
        }
    }
}
