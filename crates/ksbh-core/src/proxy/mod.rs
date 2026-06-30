use blake3::Hasher as Blake3Hasher;

pub mod service;
pub mod stages;
pub use service::ProxyService;

#[derive(Debug)]
pub struct ProxyContext {
    pub config: crate::KsbhArc<crate::config::Config>,
    pub req_start: ::std::time::Instant,
    pub req_id: uuid::Uuid,

    pub observed: Option<ObservedRequest>,
    pub routed: Option<RoutedRequest>,
    pub buffered_body: Option<bytes::Bytes>,
    pub fallback_error_body: Option<bytes::Bytes>,

    pub metrics: crate::KsbhVec<crate::metrics::module_metric::ModuleMetric>,
}

impl ProxyContext {
    pub fn new(config: crate::KsbhArc<crate::config::Config>) -> Self {
        Self {
            config,
            req_start: ::std::time::Instant::now(),
            req_id: uuid::Uuid::new_v4(),
            observed: None,
            routed: None,
            buffered_body: None,
            fallback_error_body: None,
            metrics: Vec::new().into(),
        }
    }
}

#[derive(Debug, Clone, Copy, serde::Deserialize, serde::Serialize)]
pub struct ProxySession {
    pub id: uuid::Uuid,
}

#[derive(Debug, Clone)]
pub struct ValidRequestInformation {
    pub scheme: http::uri::Scheme,
    pub host: ksbh_types::KsbhStr,
    pub path: ksbh_types::KsbhStr,
    pub method: http::Method,
    pub client_information: PartialClientInformation,
    pub config: crate::KsbhArc<crate::config::Config>,
    pub req_match: crate::routing::RequestMatch,
    pub session_id: uuid::Uuid,
}

#[derive(Debug, Clone)]
pub struct PartialRequestInformation {
    pub http_request_info: ksbh_types::prelude::HttpRequest,
    pub client_information: PartialClientInformation,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ClientInformation {
    pub ip: ::std::net::IpAddr,
    pub header_hash: [u8; 32],
    pub reputation_key: [u8; 32],
}

#[derive(Debug, Clone)]
pub struct ObservedRequest {
    pub req_id: uuid::Uuid,
    pub started_at: ::std::time::Instant,
    pub client: ClientInformation,
    pub session_id: uuid::Uuid,
    pub has_session: bool,
    pub http_request: ksbh_types::requests::http_request::HttpRequest,
    pub is_websocket_handshake: bool,
}

#[derive(Debug, Clone)]
pub struct RoutedRequest {
    pub route_match: crate::routing::RequestMatch,
    pub scheme: http::uri::Scheme,
    pub host: ksbh_types::KsbhStr,
    pub path: ksbh_types::KsbhStr,
    pub method: http::Method,
    pub client_info: PartialClientInformation,
    pub session_id: uuid::Uuid,
}

#[derive(Debug, Hash, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct PartialClientInformation {
    pub ip: ::std::net::IpAddr,
    pub user_agent: Option<ksbh_types::KsbhStr>,
}

impl ValidRequestInformation {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        scheme: http::uri::Scheme,
        host: ksbh_types::KsbhStr,
        path: ksbh_types::KsbhStr,
        method: http::Method,
        client_information: PartialClientInformation,
        config: crate::KsbhArc<crate::config::Config>,
        req_match: crate::routing::RequestMatch,
        session_id: uuid::Uuid,
    ) -> Self {
        Self {
            scheme,
            host,
            path,
            method,
            client_information,
            config,
            req_match,
            session_id,
        }
    }
}

impl PartialClientInformation {
    pub fn new(ip: ::std::net::IpAddr) -> Self {
        Self {
            ip,
            user_agent: None,
        }
    }
}

impl ClientInformation {
    pub fn from_headers(ip: ::std::net::IpAddr, headers: &http::HeaderMap) -> Self {
        Self::from_parts(ip, headers)
    }

    pub fn stable_filtered_header_hash(headers: &http::HeaderMap) -> [u8; 32] {
        let mut normalized_headers = headers
            .iter()
            .filter_map(|(name, value)| {
                let name = name.as_str().to_ascii_lowercase();
                if Self::is_excluded_identity_header(&name) {
                    return None;
                }
                Some((name, value.as_bytes().to_vec()))
            })
            .collect::<crate::KsbhVec<_>>();

        normalized_headers.sort_unstable_by(|(name_a, value_a), (name_b, value_b)| {
            name_a
                .cmp(name_b)
                .then_with(|| value_a.as_slice().cmp(value_b.as_slice()))
        });

        let mut hasher = Blake3Hasher::new();
        hasher.update(b"ksbh:headers");
        for (name, value) in normalized_headers {
            hasher.update(name.as_bytes());
            hasher.update(&[0]);
            hasher.update(&value);
            hasher.update(&[0]);
        }
        *hasher.finalize().as_bytes()
    }

    fn is_excluded_identity_header(name: &str) -> bool {
        matches!(
            name,
            "authorization"
                | "proxy-authorization"
                | "cookie"
                | "set-cookie"
                | "host"
                | "connection"
                | "upgrade"
                | "keep-alive"
                | "transfer-encoding"
                | "te"
                | "trailer"
                | "content-length"
                | "content-type"
                | "content-encoding"
                | "content-language"
                | "content-disposition"
                | "content-location"
                | "content-range"
                | "accept"
                | "accept-charset"
                | "accept-encoding"
                | "accept-language"
                | "accept-datetime"
                | "cache-control"
                | "pragma"
                | "prefer"
                | "range"
                | "if-match"
                | "if-none-match"
                | "if-modified-since"
                | "if-unmodified-since"
                | "if-range"
                | "via"
                | "forwarded"
                | "forward"
                | "x-forwarded-for"
                | "x-forwarded-host"
                | "x-forwarded-proto"
                | "x-forwarded-port"
                | "x-forwarded-server"
                | "x-forwarded-prefix"
                | "x-forwarded"
                | "x-real-ip"
                | "x-cluster-client-ip"
                | "x-original-forwarded-for"
                | "x-forwarded-client-cert"
                | "cf-connecting-ip"
                | "true-client-ip"
                | "proxy-connection"
                | "x-forwarded-scheme"
                | "x-http-method-override"
                | "x-method-override"
                | "x-redirect-by"
        )
    }

    fn reputation_key_from_parts(ip: ::std::net::IpAddr, header_hash: [u8; 32]) -> [u8; 32] {
        let mut hasher = Blake3Hasher::new();
        hasher.update(b"ksbh:reputation:identity");
        match ip {
            ::std::net::IpAddr::V4(ipv4) => {
                hasher.update(&ipv4.octets());
            }
            ::std::net::IpAddr::V6(ipv6) => {
                hasher.update(&ipv6.octets());
            }
        }
        hasher.update(&header_hash);
        *hasher.finalize().as_bytes()
    }

    fn from_parts(ip: ::std::net::IpAddr, headers: &http::HeaderMap) -> Self {
        let header_hash = Self::stable_filtered_header_hash(headers);
        let reputation_key = Self::reputation_key_from_parts(ip, header_hash);
        Self {
            ip,
            header_hash,
            reputation_key,
        }
    }

    pub fn from_session(session: &pingora_proxy::Session, config: &crate::Config) -> Option<Self> {
        let trust = config.trusts_forwarded_headers_from(
            session
                .client_addr()
                .and_then(|a| a.as_inet().map(|i| i.ip())),
        );
        let ip = crate::utils::get_client_ip_from_session(session, trust)?;
        Some(Self::from_parts(ip, &session.req_header().headers))
    }
}

impl ::std::borrow::Borrow<::std::net::IpAddr> for ClientInformation {
    fn borrow(&self) -> &::std::net::IpAddr {
        &self.ip
    }
}

impl ::std::fmt::Display for ClientInformation {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.ip)
    }
}

impl ::std::borrow::Borrow<::std::net::IpAddr> for PartialClientInformation {
    fn borrow(&self) -> &::std::net::IpAddr {
        &self.ip
    }
}

impl ::std::fmt::Display for PartialClientInformation {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.ip)?;
        if let Some(ua) = &self.user_agent {
            write!(f, " - {}", ua)?;
        }
        Ok(())
    }
}

impl From<ClientInformation> for PartialClientInformation {
    fn from(value: ClientInformation) -> Self {
        Self {
            ip: value.ip,
            user_agent: None,
        }
    }
}

impl redis::ToRedisArgs for PartialClientInformation {
    fn write_redis_args<W>(&self, out: &mut W)
    where
        W: ?Sized + redis::RedisWrite,
    {
        if let Ok(encoded) = rmp_serde::to_vec(self) {
            out.write_arg(&encoded);
        }
    }
}

impl redis::ToSingleRedisArg for PartialClientInformation {}

#[cfg(test)]
mod tests {
    use super::ClientInformation;
    use std::net::{IpAddr, Ipv4Addr};

    #[test]
    fn stable_filtered_header_hash_is_deterministic_and_order_independent() {
        let mut headers_a = http::HeaderMap::new();
        headers_a.insert("x-stable", http::HeaderValue::from_static("alpha"));
        headers_a.insert("x-another", http::HeaderValue::from_static("beta"));
        headers_a.insert(
            http::header::COOKIE,
            http::HeaderValue::from_static("session=a"),
        );
        headers_a.insert(
            http::header::AUTHORIZATION,
            http::HeaderValue::from_static("secret-a"),
        );
        let mut headers_b = http::HeaderMap::new();
        headers_b.insert(
            http::header::AUTHORIZATION,
            http::HeaderValue::from_static("secret-b"),
        );
        headers_b.insert("x-another", http::HeaderValue::from_static("beta"));
        headers_b.insert(
            http::header::COOKIE,
            http::HeaderValue::from_static("session=b"),
        );
        headers_b.insert("x-stable", http::HeaderValue::from_static("alpha"));
        assert_eq!(
            ClientInformation::stable_filtered_header_hash(&headers_a),
            ClientInformation::stable_filtered_header_hash(&headers_b)
        );
    }

    #[test]
    fn stable_filtered_header_hash_ignores_excluded_headers() {
        let mut headers_a = http::HeaderMap::new();
        headers_a.insert("x-stable", http::HeaderValue::from_static("alpha"));
        headers_a.insert(
            http::header::AUTHORIZATION,
            http::HeaderValue::from_static("one"),
        );
        let mut headers_b = http::HeaderMap::new();
        headers_b.insert("x-stable", http::HeaderValue::from_static("alpha"));
        headers_b.insert(
            http::header::AUTHORIZATION,
            http::HeaderValue::from_static("two"),
        );
        assert_eq!(
            ClientInformation::stable_filtered_header_hash(&headers_a),
            ClientInformation::stable_filtered_header_hash(&headers_b)
        );
    }

    #[test]
    fn stable_filtered_header_hash_changes_when_included_header_changes() {
        let mut headers_a = http::HeaderMap::new();
        headers_a.insert("x-stable", http::HeaderValue::from_static("alpha"));
        let mut headers_b = http::HeaderMap::new();
        headers_b.insert("x-stable", http::HeaderValue::from_static("bravo"));
        assert_ne!(
            ClientInformation::stable_filtered_header_hash(&headers_a),
            ClientInformation::stable_filtered_header_hash(&headers_b)
        );
    }

    #[test]
    fn reputation_key_changes_when_ip_changes_with_same_headers() {
        let mut headers = http::HeaderMap::new();
        headers.insert("x-stable", http::HeaderValue::from_static("alpha"));
        headers.insert("x-noisy", http::HeaderValue::from_static("ignored"));
        let client_a =
            ClientInformation::from_parts(IpAddr::V4(Ipv4Addr::new(192, 0, 2, 10)), &headers);
        let client_b =
            ClientInformation::from_parts(IpAddr::V4(Ipv4Addr::new(192, 0, 2, 11)), &headers);
        assert_eq!(client_a.header_hash, client_b.header_hash);
        assert_ne!(client_a.reputation_key, client_b.reputation_key);
    }
}
