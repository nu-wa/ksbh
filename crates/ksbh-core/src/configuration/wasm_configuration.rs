use ::std::num::{NonZeroU32, NonZeroUsize};

use tokio::time::Duration;

use serde::Deserialize;

use ksbh_modules_runtime::prelude::Capability;

pub(super) const MAX_REQUEST_BODY_SIZE: usize = 64 * 1024;

#[expect(
    clippy::unreachable,
    reason = "evaluated at compile time, a zero here fails the build"
)]
const DEFAULT_MEMORY_SIZE_MIB: NonZeroUsize = match NonZeroUsize::new(16) {
    Some(size) => size,
    None => unreachable!(),
};

#[expect(
    clippy::unreachable,
    reason = "evaluated at compile time, a zero here fails the build"
)]
const DEFAULT_TABLE_SIZE: NonZeroUsize = match NonZeroUsize::new(1024) {
    Some(size) => size,
    None => unreachable!(),
};

#[expect(
    clippy::unreachable,
    reason = "evaluated at compile time, a zero here fails the build"
)]
const DEFAULT_MAX_REQUEST_BODY_SIZE: NonZeroUsize = match NonZeroUsize::new(MAX_REQUEST_BODY_SIZE) {
    Some(size) => size,
    None => unreachable!(),
};

#[expect(
    clippy::unreachable,
    reason = "evaluated at compile time, a zero here fails the build"
)]
const DEFAULT_OUTBOUND_HTTP_MAX_RESPONSE_SIZE: NonZeroUsize = match NonZeroUsize::new(1024 * 1024) {
    Some(size) => size,
    None => unreachable!(),
};

#[expect(
    clippy::unreachable,
    reason = "evaluated at compile time, a zero here fails the build"
)]
const DEFAULT_POOLING_MAX_INSTANCES: NonZeroU32 = match NonZeroU32::new(64) {
    Some(count) => count,
    None => unreachable!(),
};

/// Bytes of each pooled memory and table that stay mapped between calls. A call that reuses the
/// slot then does not page-fault them back in.
const DEFAULT_POOLING_KEEP_RESIDENT_KIB: u32 = 64;

#[expect(
    clippy::unreachable,
    reason = "evaluated at compile time, a zero here fails the build"
)]
const DEFAULT_REUSE_MAX_CALLS: NonZeroU32 = match NonZeroU32::new(1000) {
    Some(count) => count,
    None => unreachable!(),
};

#[expect(
    clippy::unreachable,
    reason = "evaluated at compile time, a zero here fails the build"
)]
const DEFAULT_REUSE_MAX_IDLE: NonZeroU32 = match NonZeroU32::new(8) {
    Some(count) => count,
    None => unreachable!(),
};

#[derive(Debug, Clone, Copy, serde::Deserialize)]
#[serde(rename_all = "kebab-case")]
#[derive(Default)]
pub enum ModuleFailurePolicy {
    #[default]
    FailClosed,
    FailOpen,
}

/// Wasmtime's pooling instance allocator. Each module call takes one pool slot, and the pool
/// reuses that memory between calls instead of mapping new memory each time.
#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct PoolingConfig {
    /// On by default. Turn it off to use wasmtime's on-demand allocator, which maps new memory
    /// for every call and is slower.
    pub enabled: bool,
    /// Module calls that can run at once. A call beyond this waits for a free slot, within the
    /// module timeout. The pool cannot grow while the process runs.
    pub max_instances: NonZeroU32,
    /// KiB of each pooled linear memory and table kept mapped after a call. `0` releases them all,
    /// which saves memory and costs a page fault per touched page on the next call.
    pub keep_resident_kib: u32,
}

/// Keeps guest instances warm between calls instead of creating one per call. A reused instance
/// keeps its guest memory, so modules must not rely on a clean start. On by default.
#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ReuseConfig {
    pub enabled: bool,
    /// Calls one instance serves before it is dropped and replaced.
    pub max_calls: NonZeroU32,
    /// Idle instances kept per module.
    pub max_idle: NonZeroU32,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct WasmConfig {
    /// Guest memory limit in MiB.
    pub memory_size: NonZeroUsize,
    pub table_size: NonZeroUsize,
    #[serde(with = "humantime_serde")]
    pub timeout: Duration,
    pub allowed_capabilities: Vec<String>,
    pub failure_policy: ModuleFailurePolicy,
    pub max_request_body_size: NonZeroUsize,
    #[serde(with = "humantime_serde")]
    pub request_body_timeout: Duration,
    /// Total time for one outbound `http.fetch` call.
    #[serde(with = "humantime_serde")]
    pub outbound_http_timeout: Duration,
    /// Largest response body, in bytes, that `http.fetch` returns to a guest.
    pub outbound_http_max_response_size: NonZeroUsize,
    pub pooling: PoolingConfig,
    pub reuse: ReuseConfig,
    /// Where compiled modules are cached between starts. The cache holds native code, so the
    /// directory must be writable by KSBH alone. Defaults to `ksbh/modules` in the user's cache
    /// directory.
    pub cache_directory: Option<::std::path::PathBuf>,
}

#[derive(Clone)]
pub struct ResolvedWasmConfig {
    pub cache_directory: Option<::std::path::PathBuf>,
    /// Guest memory limit in bytes.
    pub memory_size: usize,
    pub table_size: usize,
    pub timeout: Duration,
    pub allowed_capabilities: Vec<Capability>,
    pub failure_policy: ModuleFailurePolicy,
    pub max_request_body_size: usize,
    pub request_body_timeout: Duration,
    pub outbound_http_timeout: Duration,
    pub outbound_http_max_response_size: usize,
    pub pooling: PoolingConfig,
    pub reuse: ReuseConfig,
}

impl Default for WasmConfig {
    fn default() -> Self {
        Self {
            memory_size: DEFAULT_MEMORY_SIZE_MIB,
            table_size: DEFAULT_TABLE_SIZE,
            timeout: Duration::from_secs(10),
            allowed_capabilities: Vec::new(),
            failure_policy: ModuleFailurePolicy::default(),
            max_request_body_size: DEFAULT_MAX_REQUEST_BODY_SIZE,
            request_body_timeout: Duration::from_secs(10),
            outbound_http_timeout: Duration::from_secs(2),
            outbound_http_max_response_size: DEFAULT_OUTBOUND_HTTP_MAX_RESPONSE_SIZE,
            pooling: PoolingConfig::default(),
            reuse: ReuseConfig::default(),
            cache_directory: None,
        }
    }
}

impl Default for PoolingConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            max_instances: DEFAULT_POOLING_MAX_INSTANCES,
            keep_resident_kib: DEFAULT_POOLING_KEEP_RESIDENT_KIB,
        }
    }
}

impl Default for ReuseConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            max_calls: DEFAULT_REUSE_MAX_CALLS,
            max_idle: DEFAULT_REUSE_MAX_IDLE,
        }
    }
}
