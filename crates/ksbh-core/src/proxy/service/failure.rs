use pingora::proxy::Session;

use crate::{metrics::StageTimer, proxy::ProxyContext};

impl super::ProxyService {
    pub(super) async fn render_failure(
        &self,
        session: &mut Session,
        pingora_error: &pingora::Error,
        ctx: &mut ProxyContext,
    ) -> pingora::proxy::FailToProxy {
        let _stage = StageTimer::new("fail_to_proxy", ctx.req_id);

        let status = match pingora_error.etype() {
            pingora::ErrorType::ReadTimedout
                if pingora_error.esource() == &pingora::ErrorSource::Upstream =>
            {
                http::StatusCode::GATEWAY_TIMEOUT
            }
            pingora::ErrorType::HTTPStatus(code) => {
                http::StatusCode::from_u16(*code).unwrap_or(http::StatusCode::INTERNAL_SERVER_ERROR)
            }
            _ => match pingora_error.esource() {
                pingora::ErrorSource::Upstream => http::StatusCode::BAD_GATEWAY,
                pingora::ErrorSource::Downstream => match pingora_error.etype() {
                    pingora::ErrorType::ReadError
                    | pingora::ErrorType::WriteError
                    | pingora::ErrorType::ConnectionClosed
                    | pingora::ErrorType::H2Error => {
                        return pingora::proxy::FailToProxy {
                            error_code: 0,
                            can_reuse_downstream: false,
                        };
                    }
                    _ => http::StatusCode::BAD_REQUEST,
                },
                pingora::ErrorSource::Internal | pingora::ErrorSource::Unset => {
                    // A failed write of KSBH's own answer: the client is gone. A second answer
                    // cannot be written, and trying panics Pingora's compression.
                    if matches!(
                        pingora_error.etype(),
                        pingora::ErrorType::ReadError
                            | pingora::ErrorType::WriteError
                            | pingora::ErrorType::ConnectionClosed
                            | pingora::ErrorType::H2Error
                    ) {
                        return pingora::proxy::FailToProxy {
                            error_code: 0,
                            can_reuse_downstream: false,
                        };
                    }
                    http::StatusCode::INTERNAL_SERVER_ERROR
                }
            },
        };

        let error_code = status.as_u16();

        if session.response_written().is_none()
            && let Err(e) = self
                .write_error_response(session, ctx, status, http::HeaderMap::new())
                .await
        {
            tracing::error!(?e, "failed to write KSBH error response");
        }

        if session.response_written().is_none()
            && let Err(e) = session.respond_error(error_code).await
        {
            tracing::error!(?e, "failed to write fallback error response");
        }
        pingora::proxy::FailToProxy {
            error_code,
            can_reuse_downstream: false,
        }
    }
}
