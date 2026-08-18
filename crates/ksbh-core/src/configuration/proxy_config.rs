use serde::Deserialize;

use crate::constants;

#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ProxyConfig {
    pub trusted_proxies: Vec<ipnet::IpNet>,
    pub header: ProxyHeader,
}

#[derive(Debug, Clone)]
pub struct ResolvedProxyConfig {
    pub trusted_proxies: Vec<ipnet::IpNet>,
    pub header: http::HeaderMap,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ProxyHeader {
    pub value: String,
    pub name: String,
}

impl Default for ProxyConfig {
    fn default() -> Self {
        Self {
            trusted_proxies: Vec::new(),
            header: ProxyHeader::default(),
        }
    }
}

impl Default for ProxyHeader {
    fn default() -> Self {
        Self {
            value: constants::KSBH_PROXY_HEADER_VALUE.into(),
            name: constants::KSBH_PROXY_HEADER_NAME.into(),
        }
    }
}
