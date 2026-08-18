use serde::Deserialize;

use super::ConfigSecretVariable;

#[derive(Debug, Default, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct StorageConfig {
    pub redis_url: Option<ConfigSecretVariable>,
}

#[derive(Debug, Clone)]
pub struct ResolvedStorageConfig {
    pub redis_url: Option<String>,
}
