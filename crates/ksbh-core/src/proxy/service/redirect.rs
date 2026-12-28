use crate::{
    proxy::{ProxyRequest, ProxyResponse, error::ProxyError},
    routing::MatchedRoute,
};

impl super::ProxyService {
    /// The redirect the matched route answers with, if it has one. A part the
    /// redirect leaves out keeps the request's; the query is always kept.
    pub(super) fn route_redirect(
        &self,
        request: &ProxyRequest,
        route: &MatchedRoute,
    ) -> Result<Option<ProxyResponse>, ProxyError> {
        let Some(redirect) = &route.filters.redirect else {
            return Ok(None);
        };

        let scheme = redirect.scheme.as_ref().unwrap_or(&request.scheme);
        let host = redirect
            .host
            .as_deref()
            .unwrap_or_else(|| request.authority.host());
        let port = match (redirect.port, &redirect.scheme) {
            (Some(port), _) => Some(port),
            (None, Some(_)) => None,
            (None, None) => request.authority.port_u16(),
        };
        let default_port = if *scheme == http::uri::Scheme::HTTPS {
            443
        } else {
            80
        };
        let path = match &redirect.path {
            Some(rewrite) => rewrite.apply(&route.path, request.path_and_query.path()),
            None => request.path_and_query.path().to_string(),
        };

        let mut location = format!("{scheme}://{host}");
        if let Some(port) = port.filter(|port| *port != default_port) {
            location.push_str(&format!(":{port}"));
        }
        location.push_str(&path);
        if let Some(query) = request.path_and_query.query() {
            location.push_str(&format!("?{query}"));
        }

        let mut headers = http::HeaderMap::new();
        headers.insert(
            http::header::LOCATION,
            http::HeaderValue::try_from(location).map_err(|error| {
                ProxyError::InternalError(format!("invalid redirect location: {error}"))
            })?,
        );
        Ok(Some(ProxyResponse {
            status: redirect.status,
            headers,
            body: Some(bytes::Bytes::new()),
        }))
    }
}
