use ::std::num::NonZeroUsize;

use serde::Deserialize;

#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ServerConfig {
    pub tcp_options: TCPOptions,
    pub threads: NonZeroUsize,
    /// Seconds to drain accepted requests during graceful shutdown.
    pub grace_period_seconds: u64,
    /// Seconds Pingora allows final runtime teardown after the grace period.
    pub graceful_shutdown_timeout_seconds: u64,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct TCPOptions {
    pub fast_open_queue_size: NonZeroUsize,
    pub reuse_port: bool,
}

impl Default for ServerConfig {
    fn default() -> Self {
        Self {
            tcp_options: TCPOptions::default(),
            // Follows the CPUs this process may use, including a container's CPU limit.
            threads: ::std::thread::available_parallelism().unwrap_or(NonZeroUsize::MIN),
            grace_period_seconds: 25,
            graceful_shutdown_timeout_seconds: 5,
        }
    }
}

impl Default for TCPOptions {
    fn default() -> Self {
        Self {
            fast_open_queue_size: NonZeroUsize::MIN.saturating_add(11),
            reuse_port: false,
        }
    }
}
