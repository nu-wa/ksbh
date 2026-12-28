use ::std::{
    fmt::Write as _,
    io::{Cursor, Write as _},
    net::IpAddr,
};

use bytes::Bytes;
use http::{
    HeaderMap, HeaderName, HeaderValue, Method,
    header::HOST,
    uri::{Authority, PathAndQuery, Scheme},
};
use pingora::prelude::Session;

use crate::configuration::Configuration;

use super::error::ProxyError;

pub(crate) mod path;

#[derive(Debug, Clone)]
pub struct DownStreamClient {
    pub(crate) address: IpAddr,
    pub(crate) keys: crate::clients::ClientKeys,
    direct_peer: IpAddr,
    /// Addresses a trusted peer reported in `X-Forwarded-For`. Empty for any other peer.
    forwarded_prefix: Vec<IpAddr>,
}

pub struct ProxyRequest {
    pub method: Method,
    pub scheme: Scheme,
    pub authority: Authority,
    /// Set only when the client wrote the host with uppercase letters. Read it with `host()`.
    lowercased_host: Option<String>,
    pub port: u16,
    /// Normalized, see [`path::normalize`].
    pub path_and_query: PathAndQuery,
    /// Set when normalizing changed the path. Upstream then gets `path_and_query`.
    pub path_changed: bool,
    /// Empty until `load_headers` runs. Only modules and static files read it, so a request that
    /// is only proxied never copies its headers.
    pub headers: HeaderMap,
    /// Set when a module replaced `headers`. Upstream then gets the header set rebuilt from
    /// `headers`. Otherwise Pingora's upstream copy of the downstream headers is already correct.
    pub module_changed_headers: bool,
    pub body: Option<Bytes>,
    pub client: DownStreamClient,
}

impl DownStreamClient {
    /// The canonical `X-Forwarded-For` value: the trusted addresses, then the direct peer. Built
    /// on demand, because storing it and cloning it costs a second allocation.
    pub(crate) fn x_forwarded_for(&self) -> Result<HeaderValue, ProxyError> {
        let value = if self.forwarded_prefix.is_empty() {
            // One address fits on the stack. 45 bytes is the longest textual IPv6 address.
            let mut buffer = Cursor::new([0u8; 45]);
            write!(buffer, "{}", self.direct_peer).map_err(|error| {
                ProxyError::InternalError(format!("failed to format the client address: {error}"))
            })?;
            let length = buffer.position() as usize;
            #[expect(
                clippy::indexing_slicing,
                reason = "length is the cursor position within the buffer"
            )]
            HeaderValue::from_bytes(&buffer.get_ref()[..length])
        } else {
            let mut value = String::new();
            for address in &self.forwarded_prefix {
                #[expect(
                    clippy::let_underscore_must_use,
                    reason = "writing to a String cannot fail"
                )]
                let _ = write!(value, "{address}, ");
            }
            #[expect(
                clippy::let_underscore_must_use,
                reason = "writing to a String cannot fail"
            )]
            let _ = write!(value, "{}", self.direct_peer);
            HeaderValue::from_maybe_shared(Bytes::from(value))
        };

        value.map_err(|error| {
            ProxyError::InternalError(format!(
                "failed to create the canonical X-Forwarded-For header: {error}"
            ))
        })
    }
}

impl ProxyRequest {
    pub fn from_session(session: &Session, cfg: &Configuration) -> Result<Self, ProxyError> {
        let request_header = session.req_header();
        ::std::str::from_utf8(request_header.raw_path()).map_err(|_error| {
            ProxyError::RequestParseError("path contains non-UTF-8 bytes".to_string())
        })?;

        let direct_peer = session
            .client_addr()
            .and_then(|address| address.as_inet())
            .map(|address| address.ip().to_canonical())
            .ok_or_else(|| {
                ProxyError::RequestParseError("missing downstream client address".to_string())
            })?;
        let is_trusted = |address| {
            cfg.proxy
                .trusted_proxies
                .iter()
                .any(|network| network.contains(&address))
        };

        let mut forwarded_prefix = Vec::new();

        if is_trusted(direct_peer) {
            // Read from the right, where the trusted proxies wrote. A client controls the left
            // end, so reading stops at the first entry that is not an address and keeps the rest.
            let values: Vec<_> = request_header
                .headers
                .get_all("x-forwarded-for")
                .iter()
                .collect();
            'headers: for value in values.into_iter().rev() {
                let Ok(value) = value.to_str() else {
                    break;
                };

                for entry in value.rsplit(',').map(str::trim) {
                    let unbracketed = entry
                        .strip_prefix('[')
                        .and_then(|entry| entry.strip_suffix(']'))
                        .unwrap_or(entry);
                    let address = match unbracketed.parse::<IpAddr>() {
                        Ok(address) => address,
                        Err(_) => match entry.parse::<::std::net::SocketAddr>() {
                            Ok(address) => address.ip(),
                            Err(_) => break 'headers,
                        },
                    };

                    forwarded_prefix.push(address.to_canonical());
                }
            }
            forwarded_prefix.reverse();
        }

        let client_address = ::std::iter::once(direct_peer)
            .chain(forwarded_prefix.iter().rev().copied())
            .find(|address| !is_trusted(*address))
            .unwrap_or(direct_peer);

        let client = DownStreamClient {
            address: client_address,
            keys: crate::clients::ClientKeys::new(
                client_address,
                &cfg.proxy.client_keys,
                &cfg.proxy.reputation_key,
            ),
            direct_peer,
            forwarded_prefix,
        };

        let authority = match request_header.uri.authority() {
            Some(authority) => authority.clone(),
            None => {
                let host = request_header
                    .headers
                    .get(HOST)
                    .ok_or_else(|| {
                        ProxyError::RequestParseError("missing Host header".to_string())
                    })?
                    .to_str()
                    .map_err(|_error| {
                        ProxyError::RequestParseError("Host header is not UTF-8".to_string())
                    })?;
                host.parse::<Authority>().map_err(|_error| {
                    ProxyError::RequestParseError("invalid Host header".to_string())
                })?
            }
        };

        let downstream_scheme = if session
            .digest()
            .is_some_and(|digest| digest.ssl_digest.is_some())
        {
            Scheme::HTTPS
        } else {
            Scheme::HTTP
        };
        let scheme = if is_trusted(direct_peer) {
            let mut values = request_header.headers.get_all("x-forwarded-proto").iter();
            if let (Some(value), None) = (values.next(), values.next())
                && let Ok(value) = value.to_str()
            {
                match value.trim() {
                    "http" => Scheme::HTTP,
                    "https" => Scheme::HTTPS,
                    _ => downstream_scheme,
                }
            } else {
                downstream_scheme
            }
        } else {
            downstream_scheme
        };

        // Pingora reads a target such as `admin` as the path `/` but forwards the bytes as they
        // were sent, so only the forms whose path KSBH can read are accepted.
        let raw = ::std::str::from_utf8(request_header.raw_path()).map_err(|_error| {
            ProxyError::RequestParseError("request target is not UTF-8".to_string())
        })?;
        if !(raw.starts_with('/')
            || raw == "*"
            || raw.split_once("://").is_some_and(|(scheme, _)| {
                scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https")
            }))
        {
            return Err(ProxyError::RequestParseError(
                "request target must be a path or an absolute http URL".to_string(),
            ));
        }
        let sent = request_header.uri.path_and_query().ok_or_else(|| {
            ProxyError::RequestParseError("request target has no path".to_string())
        })?;
        let normalized = path::normalize(sent.path()).ok_or_else(|| {
            ProxyError::RequestParseError("path contains an invalid percent escape".to_string())
        })?;
        let path_changed = *normalized != *sent.path();
        let path_and_query = if path_changed {
            let mut target = normalized.into_owned();
            if let Some(query) = sent.query() {
                target.push('?');
                target.push_str(query);
            }
            PathAndQuery::from_maybe_shared(Bytes::from(target)).map_err(|_error| {
                ProxyError::RequestParseError("invalid request path".to_string())
            })?
        } else {
            sent.clone()
        };

        let host = authority.host();
        let host = host.strip_suffix('.').unwrap_or(host);
        // `a.test..` would miss the route for `a.test` and fall through to a catch-all route.
        if host.split('.').any(str::is_empty) {
            return Err(ProxyError::RequestParseError(
                "host has an empty label".to_string(),
            ));
        }

        let lowercased_host = host
            .bytes()
            .any(|byte| byte.is_ascii_uppercase())
            .then(|| host.to_ascii_lowercase());

        Ok(Self {
            method: request_header.method.clone(),
            scheme: scheme.clone(),
            lowercased_host,
            port: authority
                .port_u16()
                .unwrap_or(if scheme == Scheme::HTTPS { 443 } else { 80 }),
            authority,
            path_and_query,
            path_changed,
            headers: HeaderMap::new(),
            module_changed_headers: false,
            body: None,
            client,
        })
    }

    /// The requested host, lowercase and without a trailing dot.
    /// Serves the request as if it were for `authority` and `path`: upstream
    /// gets both, and `host()` reads the new host.
    pub(crate) fn retarget(&mut self, authority: Authority, path: PathAndQuery) {
        self.authority = authority;
        self.lowercased_host = None;
        self.path_and_query = path;
        self.path_changed = true;
    }

    pub fn host(&self) -> &str {
        match &self.lowercased_host {
            Some(host) => host,
            None => {
                let host = self.authority.host();
                host.strip_suffix('.').unwrap_or(host)
            }
        }
    }

    /// Copies the downstream headers, with the canonical `X-Forwarded-For`, for code that reads
    /// `headers`.
    pub fn load_headers(&mut self, session: &Session) -> Result<(), ProxyError> {
        self.headers = session.req_header().headers.clone();
        self.headers.insert(
            HeaderName::from_static("x-forwarded-for"),
            self.client.x_forwarded_for()?,
        );
        Ok(())
    }
}
