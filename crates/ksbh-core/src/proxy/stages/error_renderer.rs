use bytes::Bytes;
use ksbh_types::prelude::ProxyProviderError;
use pingora_http::ResponseHeader;
use pingora_proxy::Session;

#[async_trait::async_trait]
pub trait ErrorRenderer: Send + Sync {
    async fn render_error_page(
        &self,
        session: &mut Session,
        code: http::StatusCode,
    ) -> Result<(), ProxyProviderError>;
}

// ── Free helpers ──

pub(crate) async fn write_error_response(
    session: &mut Session,
    code: http::StatusCode,
    body: Bytes,
) -> Result<(), ProxyProviderError> {
    let headers = ResponseHeader::build(code, None)
        .map_err(|e| ProxyProviderError::InternalErrorDetailed(e.to_string()))?;
    session
        .write_response_header(Box::new(headers), false)
        .await
        .map_err(|e| ProxyProviderError::InternalErrorDetailed(e.to_string()))?;
    session
        .write_response_body(Some(body), true)
        .await
        .map_err(|e| ProxyProviderError::InternalErrorDetailed(e.to_string()))?;
    Ok(())
}
