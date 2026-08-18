use ::std::num::NonZeroUsize;

use serde::Deserialize;

#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ServerConfig {
    pub tcp_options: TCPOptions,
    pub threads: NonZeroUsize,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct TCPOptions {
    pub fast_open_queue_size: NonZeroUsize,
    pub reuse_port: bool,
    pub keepalive: bool,
}

impl Default for ServerConfig {
    fn default() -> Self {
        Self {
            tcp_options: TCPOptions::default(),
            threads: NonZeroUsize::new(4).unwrap(),
        }
    }
}

impl Default for TCPOptions {
    fn default() -> Self {
        Self {
            fast_open_queue_size: NonZeroUsize::new(12).unwrap(),
            reuse_port: false,
            keepalive: true,
        }
    }
}
