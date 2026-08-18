use ::std::{
    default::Default,
    net::{IpAddr::V4 as IPV4, Ipv4Addr, SocketAddr},
};

use serde::Deserialize;

#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ListenersConfig {
    pub http: SocketAddr,
    pub https: SocketAddr,
    pub metrics: SocketAddr,
    pub profiling: Option<SocketAddr>,
}

impl Default for ListenersConfig {
    fn default() -> Self {
        Self {
            http: SocketAddr::new(IPV4(Ipv4Addr::new(0, 0, 0, 0)), 8080),
            https: SocketAddr::new(IPV4(Ipv4Addr::new(0, 0, 0, 0)), 8081),
            metrics: SocketAddr::new(IPV4(Ipv4Addr::new(0, 0, 0, 0)), 8082),
            profiling: None,
        }
    }
}
