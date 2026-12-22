use bytes::BytesMut;

use pingora::proxy::Session;

use crate::proxy::{ProxyContext, ProxyError};

impl super::ProxyService {
    pub(super) async fn buffer_request_body(
        &self,
        session: &mut Session,
        ctx: &mut ProxyContext,
    ) -> Result<(), ProxyError> {
        let body_is_buffered = ctx
            .request
            .as_ref()
            .ok_or_else(|| {
                ProxyError::InternalError(
                    "request body buffering requires a normalized request".to_string(),
                )
            })?
            .body
            .is_some();

        if body_is_buffered {
            return Ok(());
        }

        let limit = self.config.wasm.max_request_body_size;

        if let Some(content_length) = session
            .req_header()
            .headers
            .get(http::header::CONTENT_LENGTH)
        {
            let content_length = content_length
                .to_str()
                .map_err(|_error| {
                    ProxyError::RequestParseError(
                        "Content-Length contains invalid bytes".to_string(),
                    )
                })?
                .parse::<u64>()
                .map_err(|_error| {
                    ProxyError::RequestParseError(
                        "Content-Length is not a valid integer".to_string(),
                    )
                })?;

            if content_length > limit as u64 {
                session.set_keepalive(None);

                return Err(ProxyError::RequestBodyTooLarge);
            }
        }

        session.enable_retry_buffering();

        let result = tokio::time::timeout(self.config.wasm.request_body_timeout, async {
            let mut buffered = BytesMut::new();

            while let Some(chunk) = session.read_request_body().await? {
                let new_length = buffered
                    .len()
                    .checked_add(chunk.len())
                    .ok_or(ProxyError::RequestBodyTooLarge)?;

                if new_length > limit {
                    session.set_keepalive(None);

                    return Err(ProxyError::RequestBodyTooLarge);
                }

                buffered.extend_from_slice(&chunk);
                super::watch_body(Some(tokio::time::Instant::now()));
            }

            ctx.open_body = None;
            super::watch_body(None);

            if session.retry_buffer_truncated() {
                session.set_keepalive(None);

                return Err(ProxyError::RequestBodyTooLarge);
            }

            ctx.request
                .as_mut()
                .ok_or_else(|| {
                    ProxyError::InternalError(
                        "request disappeared while buffering its body".to_string(),
                    )
                })?
                .body = Some(buffered.freeze());

            Ok::<(), ProxyError>(())
        })
        .await;

        match result {
            Ok(r) => r,
            Err(_) => {
                session.set_keepalive(None);

                Err(ProxyError::RequestBodyTimeout)
            }
        }
    }
}
