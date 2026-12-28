use serde::Deserialize;

use super::ConfigSecretVariable;

/// The setting of a built-in feature (`https_redirect`, `compression`). A route can opt out of `on`
/// or opt in to `off` by naming the feature in its excluded or enabled modules. `enforced` is `on`
/// with no opting out.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum BuiltinMode {
    On,
    Off,
    Enforced,
}

impl BuiltinMode {
    /// Whether a request gets the feature, given what its route says: `Some(true)` for a route
    /// that enables it, `Some(false)` for one that excludes it, `None` for no opinion.
    pub fn wanted(self, route: Option<bool>) -> bool {
        match (self, route) {
            (Self::Enforced, _) => true,
            (_, Some(wanted)) => wanted,
            (mode, None) => mode == Self::On,
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ProxyConfig {
    pub https_redirect: BuiltinMode,
    /// The port clients reach HTTPS on, when it is not the one `listeners.https` binds. A redirect
    /// uses it for a client that wrote a port.
    pub https_redirect_port: Option<::std::num::NonZeroU16>,
    /// Compress responses for clients that accept it (gzip, brotli, zstd). Off by default: it
    /// costs CPU, and a route that wants it can name `compression` in its modules.
    pub compression: BuiltinMode,
    /// Compression level, 1 (fast) to 9 (small).
    pub compression_level: u32,
    pub trusted_proxies: Vec<ipnet::IpNet>,
    pub reputation_key: Option<ConfigSecretVariable>,
    pub upstream_retries: u8,
    /// How long one attempt to connect to a backend may take, TLS handshake included.
    #[serde(with = "humantime_serde")]
    pub upstream_connect_timeout: tokio::time::Duration,
    /// How long a backend may send nothing before the request is given up on. Unset by default,
    /// since event streams, gRPC streams and WebSockets may be silent for a long time.
    #[serde(with = "humantime_serde")]
    pub upstream_read_timeout: Option<tokio::time::Duration>,
    /// How many idle connections to backends are kept open for reuse, in total.
    pub upstream_idle_connections: ::std::num::NonZeroUsize,
    /// How long one write to a client may make no progress before the connection is closed.
    /// A client that stops reading holds the unsent response in memory until then.
    #[serde(with = "humantime_serde")]
    pub client_write_timeout: tokio::time::Duration,
    /// How many bits of a client address make up its `address` and `network` keys.
    pub client_keys: crate::clients::KeyPrefixes,
    /// Compute the JA4 fingerprint of TLS clients, for modules to read.
    pub ja4: bool,
    /// Path to a MaxMind ASN database (`.mmdb`), for modules to look up who announces a client's
    /// address.
    pub asn_database: Option<::std::path::PathBuf>,
    /// Largest request head in bytes: on HTTP/1 the request line and headers, on HTTP/2 the
    /// decoded header list. A larger one is refused. A client that sends most of a head and stops
    /// holds that much memory for as long as the connection stays open.
    pub max_request_head_bytes: ::std::num::NonZeroU32,
    /// A page served for requests no route matches, instead of KSBH's own 404 page.
    pub not_found: Option<NotFoundConfig>,
}

/// A page on one of the served hosts, for example `example.org` and `/404`. A
/// GET or HEAD request that no route matches, on any host, gets what that
/// page's route answers, with status 404. The address in the browser does not
/// change. Only a page proxied to a backend is used; otherwise KSBH answers
/// with its own 404 page.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NotFoundConfig {
    pub host: String,
    pub path: String,
}

#[derive(Debug, Clone)]
pub struct ResolvedNotFound {
    pub authority: http::uri::Authority,
    /// Normalized the way request paths are, so it finds the same route.
    pub path: http::uri::PathAndQuery,
}

#[derive(Debug, Clone)]
pub struct ResolvedProxyConfig {
    pub https_redirect: BuiltinMode,
    pub https_redirect_port: Option<::std::num::NonZeroU16>,
    pub compression: BuiltinMode,
    pub compression_level: u32,
    pub trusted_proxies: Vec<ipnet::IpNet>,
    pub reputation_key: [u8; 32],
    pub upstream_retries: u8,
    pub upstream_connect_timeout: tokio::time::Duration,
    pub upstream_read_timeout: Option<tokio::time::Duration>,
    pub upstream_idle_connections: ::std::num::NonZeroUsize,
    pub client_write_timeout: tokio::time::Duration,
    pub client_keys: crate::clients::KeyPrefixes,
    pub ja4: bool,
    pub asn_database: Option<::std::path::PathBuf>,
    pub max_request_head_bytes: u32,
    pub not_found: Option<ResolvedNotFound>,
}

impl Default for ProxyConfig {
    fn default() -> Self {
        Self {
            https_redirect: BuiltinMode::On,
            https_redirect_port: None,
            compression: BuiltinMode::Off,
            compression_level: 4,
            trusted_proxies: Vec::new(),
            reputation_key: None,
            upstream_retries: 1,
            upstream_connect_timeout: tokio::time::Duration::from_secs(5),
            upstream_read_timeout: None,
            upstream_idle_connections: ::std::num::NonZeroUsize::MIN.saturating_add(1023),
            client_write_timeout: tokio::time::Duration::from_secs(60),
            client_keys: Default::default(),
            ja4: false,
            asn_database: None,
            max_request_head_bytes: ::std::num::NonZeroU32::MIN.saturating_add(64 * 1024 - 1),
            not_found: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_route_overrides_on_and_off_but_not_enforced() {
        for (mode, route, expected) in [
            (BuiltinMode::On, None, true),
            (BuiltinMode::On, Some(false), false),
            (BuiltinMode::Off, None, false),
            (BuiltinMode::Off, Some(true), true),
            (BuiltinMode::Enforced, Some(false), true),
        ] {
            assert_eq!(mode.wanted(route), expected, "{mode:?} {route:?}");
        }
    }

    /// YAML 1.1 reads a bare `on` or `off` as a boolean, which the setting would reject.
    #[test]
    fn https_redirect_reads_unquoted_on_and_off_from_yaml() {
        for (text, expected) in [
            ("on", BuiltinMode::On),
            ("off", BuiltinMode::Off),
            ("enforced", BuiltinMode::Enforced),
        ] {
            let yaml = format!("https_redirect: {text}\n");
            let parsed = config::Config::builder()
                .add_source(config::File::from_str(&yaml, config::FileFormat::Yaml))
                .build()
                .and_then(|built| built.try_deserialize::<ProxyConfig>());
            assert_eq!(
                parsed.map(|proxy| proxy.https_redirect).ok(),
                Some(expected)
            );
        }
    }
}
