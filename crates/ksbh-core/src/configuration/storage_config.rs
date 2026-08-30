use ::std::num::NonZeroU32;

use serde::Deserialize;

use tokio::time::Duration;

use super::ConfigSecretVariable;

#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct StorageConfig {
    pub redis_url: Option<ConfigSecretVariable>,
    #[serde(with = "humantime_serde")]
    pub hot_ttl: Duration,
    #[serde(with = "humantime_serde")]
    pub redis_ttl: Duration,
    #[serde(with = "humantime_serde")]
    pub expiry_interval: Duration,
    #[serde(with = "humantime_serde::option")]
    pub max_ttl: Option<Duration>,
    pub max_key_size: NonZeroU32,
    pub max_value_size: NonZeroU32,
}

#[derive(Debug, Clone)]
pub struct ResolvedStorageConfig {
    pub redis_url: Option<String>,
    pub hot_ttl: Duration,
    pub redis_ttl: Duration,
    pub expiry_interval: Duration,
    pub max_ttl: Duration,
    pub max_key_size: u32,
    pub max_value_size: u32,
}

impl Default for StorageConfig {
    fn default() -> Self {
        Self {
            redis_url: None,
            hot_ttl: Duration::from_secs(3600),
            redis_ttl: Duration::from_secs(86400),
            expiry_interval: Duration::from_secs(3600),
            max_ttl: None,
            max_key_size: NonZeroU32::new(1024).expect("Impossible"),
            max_value_size: NonZeroU32::new(1_048_576).expect("Impossible"),
        }
    }
}
