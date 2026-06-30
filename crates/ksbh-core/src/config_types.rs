use ksbh_types::KsbhPathBuf;

#[derive(Debug, Clone, serde::Deserialize)]
pub struct ConfigDefaults {
    #[serde(default = "ConfigDefaults::tcp_fastopen_queue_size")]
    pub tcp_fastopen_queue_size: usize,
    #[serde(default = "ConfigDefaults::cookie_name")]
    pub cookie_name: String,
    #[serde(default = "ConfigDefaults::cookie_secure")]
    pub cookie_secure: bool,
    #[serde(default = "ConfigDefaults::proxy_header_name")]
    pub proxy_header_name: String,
    #[serde(default = "ConfigDefaults::proxy_header_value")]
    pub proxy_header_value: String,
}

impl ConfigDefaults {
    pub fn tcp_fastopen_queue_size() -> usize {
        12
    }
    pub fn cookie_name() -> String {
        "ksbh".to_string()
    }
    pub fn cookie_secure() -> bool {
        true
    }
    pub fn proxy_header_name() -> String {
        "Server".to_string()
    }
    pub fn proxy_header_value() -> String {
        "ksbh".to_string()
    }
}

impl Default for ConfigDefaults {
    fn default() -> Self {
        Self {
            tcp_fastopen_queue_size: 12,
            cookie_name: "ksbh".to_string(),
            cookie_secure: true,
            proxy_header_name: "Server".to_string(),
            proxy_header_value: "ksbh".to_string(),
        }
    }
}

#[derive(Debug, Clone, serde::Deserialize)]
pub struct ConfigPorts {
    #[serde(default = "ConfigPorts::app")]
    pub app: ksbh_types::Ports,
    #[serde(default = "ConfigPorts::external")]
    pub external: ksbh_types::Ports,
}

impl ConfigPorts {
    pub fn app() -> ksbh_types::Ports {
        ConfigPorts::default().app
    }
    pub fn external() -> ksbh_types::Ports {
        ConfigPorts::default().external
    }
}

impl Default for ConfigPorts {
    fn default() -> Self {
        Self {
            app: ksbh_types::Ports {
                http: 8080,
                https: 8081,
            },
            external: ksbh_types::Ports {
                http: 80,
                https: 443,
            },
        }
    }
}

#[derive(Debug, Clone, serde::Deserialize)]
pub struct ConfigListenAddresses {
    #[serde(default = "ConfigListenAddresses::http")]
    pub http: ::std::net::SocketAddr,
    #[serde(default = "ConfigListenAddresses::https")]
    pub https: ::std::net::SocketAddr,
    #[serde(default = "ConfigListenAddresses::internal")]
    pub internal: ::std::net::SocketAddr,
    #[serde(default = "ConfigListenAddresses::profiling")]
    pub profiling: ::std::net::SocketAddr,
    #[serde(default = "ConfigListenAddresses::prometheus")]
    pub prometheus: ::std::net::SocketAddr,
}

impl Default for ConfigListenAddresses {
    fn default() -> Self {
        Self {
            http: ::std::net::SocketAddr::new(
                ::std::net::IpAddr::V4(::std::net::Ipv4Addr::new(0, 0, 0, 0)),
                8080,
            ),
            https: ::std::net::SocketAddr::new(
                ::std::net::IpAddr::V4(::std::net::Ipv4Addr::new(0, 0, 0, 0)),
                8081,
            ),
            internal: ::std::net::SocketAddr::new(
                ::std::net::IpAddr::V4(::std::net::Ipv4Addr::new(0, 0, 0, 0)),
                8082,
            ),
            profiling: ::std::net::SocketAddr::new(
                ::std::net::IpAddr::V4(::std::net::Ipv4Addr::new(0, 0, 0, 0)),
                8083,
            ),
            prometheus: ::std::net::SocketAddr::new(
                ::std::net::IpAddr::V4(::std::net::Ipv4Addr::new(0, 0, 0, 0)),
                8084,
            ),
        }
    }
}

impl ConfigListenAddresses {
    pub fn http() -> ::std::net::SocketAddr {
        ConfigListenAddresses::default().http
    }
    pub fn https() -> ::std::net::SocketAddr {
        ConfigListenAddresses::default().https
    }
    pub fn internal() -> ::std::net::SocketAddr {
        ConfigListenAddresses::default().internal
    }
    pub fn profiling() -> ::std::net::SocketAddr {
        ConfigListenAddresses::default().profiling
    }
    pub fn prometheus() -> ::std::net::SocketAddr {
        ConfigListenAddresses::default().prometheus
    }
    pub fn internal_connect_addr(&self) -> ::std::net::SocketAddr {
        match self.internal {
            ::std::net::SocketAddr::V4(addr) => ::std::net::SocketAddr::new(
                ::std::net::IpAddr::V4(::std::net::Ipv4Addr::LOCALHOST),
                addr.port(),
            ),
            ::std::net::SocketAddr::V6(addr) => ::std::net::SocketAddr::new(
                ::std::net::IpAddr::V6(::std::net::Ipv6Addr::LOCALHOST),
                addr.port(),
            ),
        }
    }
}

#[derive(Debug, Clone, serde::Deserialize)]
pub struct ConfigFilePaths {
    #[serde(default = "ConfigFilePaths::config")]
    pub config: KsbhPathBuf,
    #[serde(default = "ConfigFilePaths::modules")]
    pub modules: KsbhPathBuf,
    #[serde(default = "ConfigFilePaths::static_content")]
    pub static_content: KsbhPathBuf,
}

impl ConfigFilePaths {
    pub fn config() -> KsbhPathBuf {
        ConfigFilePaths::default().config
    }
    pub fn modules() -> KsbhPathBuf {
        ConfigFilePaths::default().modules
    }
    pub fn static_content() -> KsbhPathBuf {
        ConfigFilePaths::default().static_content
    }
}

impl Default for ConfigFilePaths {
    fn default() -> Self {
        Self {
            config: "/app/config/config.yaml".into(),
            static_content: "/app/data/static".into(),
            modules: "/app/modules".into(),
        }
    }
}

#[derive(Debug, Clone, serde::Deserialize)]
pub struct ConfigURLPaths {
    #[serde(default = "ConfigURLPaths::modules")]
    pub modules: String,
}

impl ConfigURLPaths {
    pub fn modules() -> String {
        ConfigURLPaths::default().modules
    }
}

impl Default for ConfigURLPaths {
    fn default() -> Self {
        Self {
            modules: "/_ksbh_internal/".to_string(),
        }
    }
}

#[derive(Debug, Clone, serde::Deserialize)]
pub struct ConfigPerformance {
    #[serde(default)]
    pub tcp_fastopen: Option<usize>,
    #[serde(default)]
    pub so_reuseport: Option<bool>,
    #[serde(default)]
    pub tcp_keepalive: Option<bool>,
}

impl Default for ConfigPerformance {
    fn default() -> Self {
        Self {
            tcp_fastopen: Some(12),
            so_reuseport: None,
            tcp_keepalive: None,
        }
    }
}

/// Policy governing whether `ModuleConfiguration.spec.secret_ref` may point
/// to a namespace other than the ksbh's own namespace.
///
/// `Allow` (default) preserves the pre-existing behavior: a ksbh in
/// namespace `prod` can fetch a secret referenced by a `ModuleConfiguration`
/// from any namespace the ksbh has `Secret/get` permission on. `Deny`
/// rejects any `secret_ref` whose `namespace` differs from the ksbh's own.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CrossNamespaceSecretsPolicy {
    #[default]
    Allow,
    Deny,
}

#[derive(Debug, Clone, Default, serde::Deserialize)]
pub struct KubernetesConfig {
    /// When `Some(ns)`, the Kubernetes config provider watches only resources
    /// in namespace `ns`. When `None`, all namespaces are watched (the
    /// pre-existing cluster-wide default).
    #[serde(default)]
    pub namespace: Option<String>,

    /// When `Deny`, the modules controller rejects any
    /// `ModuleConfiguration.spec.secret_ref` whose `namespace` is not the
    /// ksbh's own namespace. Default `Allow` (backward-compatible).
    #[serde(default)]
    pub cross_namespace_secrets: CrossNamespaceSecretsPolicy,
}
