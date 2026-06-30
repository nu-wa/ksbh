use bytes::Bytes;
use ksbh_types::prelude::ProxyProviderError;
use pingora_http::ResponseHeader;
use pingora_proxy::Session;

/// ksbh-bin's implementation of the ErrorRenderer trait.
/// Renders HTML error pages using ksbh-ui — the presentation layer
/// belongs to ksbh-bin, not ksbh-core.
pub struct BinErrorRenderer;

impl BinErrorRenderer {
    pub fn new() -> Self {
        Self
    }
}

#[async_trait::async_trait]
impl ksbh_core::proxy::stages::ErrorRenderer for BinErrorRenderer {
    async fn render_error_page(
        &self,
        session: &mut Session,
        code: http::StatusCode,
    ) -> Result<(), ProxyProviderError> {
        let status_str = code.as_str();
        let Some(body) = ksbh_ui::error_pages::render_error_page_html(status_str).map(Bytes::from)
        else {
            return Ok(());
        };
        let mut headers = ResponseHeader::build(code, None).map_err(|e: pingora::BError| {
            ProxyProviderError::InternalErrorDetailed(e.to_string())
        })?;
        headers
            .insert_header(
                http::header::CONTENT_TYPE,
                http::HeaderValue::from_static("text/html; charset=utf-8"),
            )
            .map_err(ProxyProviderError::from)?;
        session
            .write_response_header(Box::new(headers), false)
            .await
            .map_err(|e: pingora::BError| {
                ProxyProviderError::InternalErrorDetailed(e.to_string())
            })?;
        session
            .write_response_body(Some(body), true)
            .await
            .map_err(|e: pingora::BError| {
                ProxyProviderError::InternalErrorDetailed(e.to_string())
            })?;
        Ok(())
    }
}

impl Default for BinErrorRenderer {
    fn default() -> Self {
        Self::new()
    }
}
