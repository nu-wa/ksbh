use ::std::num::{NonZeroU32, NonZeroUsize};

use serde::Deserialize;

use tokio::time::Duration;

use super::ConfigSecretVariable;

#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct StorageConfig {
    pub postgres_url: Option<ConfigSecretVariable>,
    #[serde(with = "humantime_serde")]
    pub hot_ttl: Duration,
    #[serde(with = "humantime_serde")]
    pub default_ttl: Duration,
    #[serde(with = "humantime_serde")]
    pub expiry_interval: Duration,
    #[serde(with = "humantime_serde::option")]
    pub max_ttl: Option<Duration>,
    pub max_key_size: NonZeroU32,
    pub max_value_size: NonZeroU32,
    /// With Postgres, a value in memory is asked for again after this long, so a sign-out or
    /// other change made through another instance takes effect here within it.
    #[serde(with = "humantime_serde")]
    pub revalidate_after: Duration,
    /// Most connections this KSBH keeps open to Postgres for storage. Module databases have a
    /// limit of their own, `modules.database.max_connections`.
    pub max_connections: NonZeroUsize,
    /// Upper bound for one Postgres command. A timeout counts as a failed command.
    #[serde(with = "humantime_serde")]
    pub command_timeout: Duration,
    /// Most entries kept in memory when no `postgres_url` is set. When this is reached, the least
    /// recently used 10% of entries are evicted at once. With Postgres, evicted entries are read back from it.
    pub memory_max_entries: NonZeroUsize,
    /// Most bytes of values kept in memory. Eviction works as for `memory_max_entries`, and either
    /// limit starts it. Keys and bookkeeping are not counted.
    pub memory_max_bytes: NonZeroUsize,
}

#[derive(Debug, Clone)]
pub struct ResolvedStorageConfig {
    pub postgres_url: Option<String>,
    pub hot_ttl: Duration,
    pub default_ttl: Duration,
    pub expiry_interval: Duration,
    pub max_ttl: Duration,
    pub max_key_size: u32,
    pub max_value_size: u32,
    pub command_timeout: Duration,
    pub revalidate_after: Duration,
    pub max_connections: usize,
    pub memory_max_entries: usize,
    pub memory_max_bytes: usize,
}

const DEFAULT_MAX_CONNECTIONS: NonZeroUsize = NonZeroUsize::MIN.saturating_add(9);

#[expect(
    clippy::unreachable,
    reason = "evaluated at compile time, a zero here fails the build"
)]
const DEFAULT_MAX_KEY_SIZE: NonZeroU32 = match NonZeroU32::new(1024) {
    Some(size) => size,
    None => unreachable!(),
};

#[expect(
    clippy::unreachable,
    reason = "evaluated at compile time, a zero here fails the build"
)]
const DEFAULT_MAX_VALUE_SIZE: NonZeroU32 = match NonZeroU32::new(1_048_576) {
    Some(size) => size,
    None => unreachable!(),
};

#[expect(
    clippy::unreachable,
    reason = "evaluated at compile time, a zero here fails the build"
)]
const DEFAULT_MEMORY_MAX_ENTRIES: NonZeroUsize = match NonZeroUsize::new(100_000) {
    Some(size) => size,
    None => unreachable!(),
};

#[expect(
    clippy::unreachable,
    reason = "evaluated at compile time, a zero here fails the build"
)]
const DEFAULT_MEMORY_MAX_BYTES: NonZeroUsize = match NonZeroUsize::new(256 << 20) {
    Some(size) => size,
    None => unreachable!(),
};

impl Default for StorageConfig {
    fn default() -> Self {
        Self {
            postgres_url: None,
            hot_ttl: Duration::from_secs(3600),
            default_ttl: Duration::from_secs(86400),
            expiry_interval: Duration::from_secs(3600),
            max_ttl: None,
            max_key_size: DEFAULT_MAX_KEY_SIZE,
            max_value_size: DEFAULT_MAX_VALUE_SIZE,
            command_timeout: Duration::from_secs(5),
            revalidate_after: Duration::from_secs(2),
            max_connections: DEFAULT_MAX_CONNECTIONS,
            memory_max_entries: DEFAULT_MEMORY_MAX_ENTRIES,
            memory_max_bytes: DEFAULT_MEMORY_MAX_BYTES,
        }
    }
}
