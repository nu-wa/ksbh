use crate::proxy::{ProxyRequest, ProxyResponse, error::ProxyError};

impl super::ProxyService {
    /// The 301 that answers a plain-HTTP request, or `None` when the request goes on. `route` is
    /// what the matched route says about the redirect, `None` for no route or no opinion.
    ///
    /// The location keeps the host as the client wrote it. A host written with a port gets the
    /// HTTPS port (`https_redirect_port`, or else the listener's), because the port the client
    /// used is the HTTP one.
    pub(super) fn https_redirect(
        &self,
        request: &ProxyRequest,
        route: Option<bool>,
        websocket: bool,
    ) -> Result<Option<ProxyResponse>, ProxyError> {
        let wanted = self.config.proxy.https_redirect.wanted(route);
        // A redirect would break the handshake of a WebSocket upgrade.
        // The port comes from the Host header, so it says nothing about how the request arrived.
        if !wanted || websocket || request.scheme == http::uri::Scheme::HTTPS {
            return Ok(None);
        }

        let mut location = format!("https://{}", request.authority.host());
        let https_port = self.config.proxy.https_redirect_port.map_or(
            self.config.listeners.https.port(),
            ::std::num::NonZeroU16::get,
        );
        if request.authority.port_u16().is_some() && https_port != 443 {
            location.push_str(&format!(":{https_port}"));
        }
        location.push_str(request.path_and_query.as_str());

        let mut headers = http::HeaderMap::new();
        headers.insert(
            http::header::LOCATION,
            http::HeaderValue::try_from(location).map_err(|error| {
                ProxyError::InternalError(format!("invalid redirect location: {error}"))
            })?,
        );
        Ok(Some(ProxyResponse {
            status: http::StatusCode::MOVED_PERMANENTLY,
            headers,
            body: Some(bytes::Bytes::new()),
        }))
    }
}
