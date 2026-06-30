pub mod error;

mod method_serde {
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    pub fn serialize<S: Serializer>(
        value: &http::Method,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        value.as_str().serialize(serializer)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<http::Method, D::Error> {
        let s = String::deserialize(deserializer)?;
        http::Method::from_bytes(s.as_bytes()).map_err(serde::de::Error::custom)
    }
}

mod scheme_serde {
    use std::str::FromStr;

    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    pub fn serialize<S: Serializer>(
        value: &http::uri::Scheme,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        value.as_str().serialize(serializer)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<http::uri::Scheme, D::Error> {
        let s = String::deserialize(deserializer)?;
        http::uri::Scheme::from_str(&s).map_err(serde::de::Error::custom)
    }
}

pub fn header_has_token(
    headers: &http::HeaderMap,
    name: impl http::header::AsHeaderName,
    token: &str,
) -> bool {
    headers
        .get(name)
        .and_then(|value| value.to_str().ok())
        .map(|value| {
            value
                .split(',')
                .any(|part| part.trim().eq_ignore_ascii_case(token))
        })
        .unwrap_or(false)
}

fn first_header_token(
    headers: &http::HeaderMap,
    name: impl http::header::AsHeaderName,
) -> Result<Option<String>, http::header::ToStrError> {
    Ok(headers
        .get(name)
        .map(|value| value.to_str())
        .transpose()?
        .and_then(|value| value.split(',').next())
        .map(|value| value.trim().to_ascii_lowercase())
        .filter(|value| !value.is_empty()))
}

fn forwarded_port(headers: &http::HeaderMap) -> Result<Option<u16>, http::header::ToStrError> {
    Ok(
        first_header_token(headers, "x-forwarded-port")?
            .and_then(|value| value.parse::<u16>().ok()),
    )
}

/// Returns true if the request is an HTTP/1.1 WebSocket upgrade.
///
/// Accepts both RFC-6455-compliant requests (`Connection: Upgrade` alongside
/// `Upgrade: websocket`) and a common legacy variant that omits
/// `Connection: Upgrade` but includes `Sec-WebSocket-Key`.
pub fn is_websocket_upgrade(headers: &http::HeaderMap) -> bool {
    if !header_has_token(headers, http::header::UPGRADE, "websocket") {
        return false;
    }

    header_has_token(headers, http::header::CONNECTION, "upgrade")
        || headers.contains_key("Sec-WebSocket-Key")
}

fn effective_request_scheme(
    req_header: &http::request::Parts,
    downstream_tls: bool,
    trust_forwarded_headers: bool,
    port: Option<u16>,
) -> Result<String, error::HttpRequestError> {
    let mut scheme = req_header
        .uri
        .scheme()
        .map(|value| value.as_str().to_ascii_lowercase())
        .unwrap_or_else(|| "http".to_string());
    let websocket_upgrade = is_websocket_upgrade(&req_header.headers);

    if downstream_tls {
        return Ok(if websocket_upgrade {
            "wss".to_string()
        } else {
            "https".to_string()
        });
    }

    if trust_forwarded_headers
        && let Some(forwarded_proto) = first_header_token(&req_header.headers, "x-forwarded-proto")?
    {
        scheme = forwarded_proto;
    }

    if websocket_upgrade {
        let tls_forwarded =
            trust_forwarded_headers && forwarded_port(&req_header.headers)? == Some(443);
        let is_secure_scheme =
            scheme.eq_ignore_ascii_case("https") || scheme.eq_ignore_ascii_case("wss");
        if is_secure_scheme || port == Some(443) || tls_forwarded {
            scheme = "wss".to_string();
        } else {
            scheme = "ws".to_string();
        }
    } else if scheme.eq_ignore_ascii_case("wss") {
        scheme = "https".to_string();
    } else if scheme.eq_ignore_ascii_case("ws") {
        scheme = "http".to_string();
    }

    Ok(scheme)
}

fn parse_host_and_port<'a>(
    req_header: &'a http::request::Parts,
) -> Result<(&'a str, Option<u16>), error::HttpRequestError> {
    let uri = &req_header.uri;
    let mut port = uri.port_u16();

    let mut host = match uri.authority() {
        Some(authority) => authority.as_str(),
        None => match uri.host() {
            Some(host) => host,
            None => match req_header.headers.get("Host") {
                Some(host_header) => host_header.to_str()?,
                None => return Err(error::HttpRequestError::InvalidRequest),
            },
        },
    };

    // In case we get an authority and a port; i.e. 'user@password:example.com:8081',
    // should not happen but let's try to handle it.
    if host.contains(':') {
        let authority_without_user = host.rsplit('@').next().unwrap_or(host);

        if let Some(port_from_req) = authority_without_user.rsplit(':').next() {
            port = port_from_req.parse::<u16>().ok();
        }

        if let Some(host_without_port) = authority_without_user.split(':').next() {
            host = host_without_port;
        }
    }

    Ok((host, port))
}

fn resolve_scheme_and_port(
    req_header: &http::request::Parts,
    config: &crate::Ports,
    downstream_tls: bool,
    trust_forwarded_headers: bool,
    parsed_port: Option<u16>,
) -> Result<(String, u16, http::uri::Scheme), error::HttpRequestError> {
    let scheme_string = effective_request_scheme(
        req_header,
        downstream_tls || parsed_port.map(|p| p == config.https).unwrap_or(false),
        trust_forwarded_headers,
        parsed_port,
    )?;
    let scheme_str = scheme_string.as_str();

    let is_secure_proto =
        scheme_str.eq_ignore_ascii_case("https") || scheme_str.eq_ignore_ascii_case("wss");
    let target_config_port = if is_secure_proto {
        config.https
    } else {
        config.http
    };
    let effective_port = parsed_port.unwrap_or(target_config_port);
    let final_scheme = if is_secure_proto {
        http::uri::Scheme::HTTPS
    } else {
        http::uri::Scheme::HTTP
    };

    Ok((scheme_string, effective_port, final_scheme))
}

fn build_base_url(scheme: &str, host: &str, effective_port: u16) -> String {
    let is_standard = (scheme.eq_ignore_ascii_case("https") && effective_port == 443)
        || (scheme.eq_ignore_ascii_case("http") && effective_port == 80)
        || (scheme.eq_ignore_ascii_case("wss") && effective_port == 443)
        || (scheme.eq_ignore_ascii_case("ws") && effective_port == 80);

    if is_standard {
        format!("{scheme}://{host}")
    } else {
        format!("{scheme}://{host}:{effective_port}")
    }
}

/// A "parsed" HTTP request with owned data for use in plugins/modules.
///
/// Parsed from a pingora session, which itself has underlying data coming
/// from [`http::request::Parts`].
///
/// All string data is copied into owned [`KsbhStr`](crate::KsbhStr) for FFI compatibility.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct HttpRequest {
    pub uri: crate::KsbhStr,
    pub base_url: crate::KsbhStr,
    pub host: crate::KsbhStr,
    pub port: u16,
    pub query: crate::requests::http_query::HttpQuery,
    #[serde(with = "scheme_serde")]
    pub scheme: http::uri::Scheme,
    pub req_uuid: uuid::Uuid,
    #[serde(with = "method_serde")]
    pub method: http::Method,
}

impl HttpRequest {
    pub fn new(
        req_header: &http::request::Parts,
        req_uuid: uuid::Uuid,
        config: &crate::Ports,
        downstream_tls: bool,
        trust_forwarded_headers: bool,
    ) -> Result<Self, error::HttpRequestError> {
        let query = crate::requests::http_query::HttpQuery::new(req_header)?;
        let (host, parsed_port) = parse_host_and_port(req_header)?;
        let (scheme_string, effective_port, final_scheme) = resolve_scheme_and_port(
            req_header,
            config,
            downstream_tls,
            trust_forwarded_headers,
            parsed_port,
        )?;
        let base_url = build_base_url(&scheme_string, host, effective_port);
        let full_uri = format!("{base_url}{query}");

        Ok(Self {
            uri: crate::KsbhStr::from(full_uri),
            query,
            host: crate::KsbhStr::from(host),
            scheme: final_scheme,
            port: effective_port,
            req_uuid,
            base_url: crate::KsbhStr::from(base_url),
            method: req_header.method.to_owned(),
        })
    }

    pub fn to_owned(&self) -> Self {
        Self {
            uri: self.uri.clone(),
            host: self.host.clone(),
            port: self.port,
            scheme: self.scheme.clone(),
            query: self.query.to_owned(),
            req_uuid: self.req_uuid,
            base_url: self.base_url.clone(),
            method: self.method.clone(),
        }
    }
}

#[cfg(feature = "test-util")]
impl HttpRequest {
    pub fn t_create(host: &str, path: Option<&[u8]>, method: Option<&str>) -> HttpRequest {
        let req_uuid = uuid::Uuid::new_v4();

        let mut headers = pingora_http::RequestHeader::build_no_case(
            method.unwrap_or("GET"),
            path.unwrap_or(b"/"),
            None,
        )
        .unwrap();

        headers.insert_header(http::header::HOST, host).unwrap();

        HttpRequest::new(
            &headers,
            req_uuid,
            &crate::Ports {
                https: 443,
                http: 80,
            },
            false,
            false,
        )
        .unwrap()
    }
}

#[cfg(test)]
mod tests {
    fn build_request_parts(path: &str, extra_headers: &[(&str, &str)]) -> http::request::Parts {
        let mut builder = http::Request::builder()
            .method(http::Method::GET)
            .uri(path)
            .header(http::header::HOST, "example.test");
        for (name, value) in extra_headers {
            builder = builder.header(*name, *value);
        }
        let request = builder.body(()).expect("build request");
        let (parts, _) = request.into_parts();
        parts
    }

    fn parse_owned(parts: &http::request::Parts) -> crate::requests::http_request::HttpRequest {
        parse_owned_with_trust(parts, false)
    }

    fn parse_owned_with_trust(
        parts: &http::request::Parts,
        trust_forwarded_headers: bool,
    ) -> crate::requests::http_request::HttpRequest {
        crate::requests::http_request::HttpRequest::new(
            parts,
            uuid::Uuid::nil(),
            &crate::Ports {
                http: 80,
                https: 443,
            },
            false,
            trust_forwarded_headers,
        )
        .expect("parse owned request")
    }

    #[test]
    fn websocket_requires_connection_upgrade_in_parser() {
        let parts = build_request_parts("/ws", &[("Upgrade", "websocket")]);
        let owned = parse_owned(&parts);

        assert_eq!(owned.base_url.as_str(), "http://example.test");
        assert_eq!(owned.scheme.as_str(), "http");
    }

    #[test]
    fn websocket_upgrade_maps_to_ws_scheme() {
        let parts = build_request_parts(
            "/ws",
            &[
                ("Upgrade", "websocket"),
                ("Connection", "keep-alive, Upgrade"),
            ],
        );
        let owned = parse_owned(&parts);

        assert_eq!(owned.base_url.as_str(), "ws://example.test");
        assert_eq!(owned.scheme.as_str(), "http");
    }

    #[test]
    fn websocket_upgrade_with_forwarded_https_maps_to_wss() {
        let parts = build_request_parts(
            "/ws",
            &[
                ("Upgrade", "websocket"),
                ("Connection", "Upgrade"),
                ("X-Forwarded-Proto", "https"),
            ],
        );
        let owned = parse_owned_with_trust(&parts, true);

        assert_eq!(owned.base_url.as_str(), "wss://example.test");
        assert_eq!(owned.scheme.as_str(), "https");
    }

    #[test]
    fn direct_tls_request_maps_to_https_without_forwarded_headers() {
        let parts = build_request_parts("/index.yaml", &[]);
        let owned = crate::requests::http_request::HttpRequest::new(
            &parts,
            uuid::Uuid::nil(),
            &crate::Ports {
                http: 80,
                https: 443,
            },
            true,
            false,
        )
        .expect("parse owned direct tls request");

        assert_eq!(owned.base_url.as_str(), "https://example.test");
        assert_eq!(owned.scheme.as_str(), "https");
    }

    #[test]
    fn untrusted_forwarded_https_does_not_upgrade_scheme() {
        let parts = build_request_parts("/index.yaml", &[("X-Forwarded-Proto", "https")]);
        let owned = parse_owned(&parts);

        assert_eq!(owned.base_url.as_str(), "http://example.test");
        assert_eq!(owned.scheme.as_str(), "http");
    }

    #[test]
    fn trusted_forwarded_https_upgrades_scheme() {
        let parts = build_request_parts("/index.yaml", &[("X-Forwarded-Proto", "https")]);
        let owned = crate::requests::http_request::HttpRequest::new(
            &parts,
            uuid::Uuid::nil(),
            &crate::Ports {
                http: 80,
                https: 443,
            },
            false,
            true,
        )
        .expect("parse owned trusted forwarded https request");

        assert_eq!(owned.base_url.as_str(), "https://example.test");
        assert_eq!(owned.scheme.as_str(), "https");
    }
}

#[cfg(test)]
mod header_helper_tests {
    use super::header_has_token;

    #[test]
    fn returns_true_for_exact_match() {
        let mut h = http::HeaderMap::new();
        h.insert("x-upgrade", "websocket".parse().unwrap());
        assert!(header_has_token(&h, "x-upgrade", "websocket"));
    }

    #[test]
    fn returns_true_case_insensitive() {
        let mut h = http::HeaderMap::new();
        h.insert("x-upgrade", "WebSocket".parse().unwrap());
        assert!(header_has_token(&h, "x-upgrade", "websocket"));
    }

    #[test]
    fn splits_on_commas() {
        let mut h = http::HeaderMap::new();
        h.insert("connection", "keep-alive, upgrade".parse().unwrap());
        assert!(header_has_token(&h, "connection", "upgrade"));
    }

    #[test]
    fn trims_whitespace_around_tokens() {
        let mut h = http::HeaderMap::new();
        h.insert("connection", "  upgrade  , keep-alive".parse().unwrap());
        assert!(header_has_token(&h, "connection", "upgrade"));
    }

    #[test]
    fn returns_false_for_missing_header() {
        let h = http::HeaderMap::new();
        assert!(!header_has_token(&h, "x-upgrade", "websocket"));
    }

    #[test]
    fn returns_false_for_non_matching_token() {
        let mut h = http::HeaderMap::new();
        h.insert("x-upgrade", "h2c".parse().unwrap());
        assert!(!header_has_token(&h, "x-upgrade", "websocket"));
    }
}
