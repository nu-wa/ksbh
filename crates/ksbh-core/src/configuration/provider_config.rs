use ::std::path::PathBuf;

use serde::Deserialize;

use tokio::time::Duration;

#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum ProviderConfig {
    File {
        path: PathBuf,
    },

    Kubernetes {
        watch_namespace: Option<String>,
        ingress_class: String,
        /// `namespace/name` of KSBH's own Service. Its addresses are written to
        /// the status of the Gateways KSBH serves.
        #[serde(default)]
        gateway_service: Option<String>,
        #[serde(default = "default_retry_interval", with = "humantime_serde")]
        retry_interval: Duration,
    },
}

impl Default for ProviderConfig {
    fn default() -> Self {
        Self::Kubernetes {
            watch_namespace: None,
            ingress_class: crate::constants::KSBH_INGRESS_CLASS.to_string(),
            gateway_service: None,
            retry_interval: default_retry_interval(),
        }
    }
}

fn default_retry_interval() -> Duration {
    Duration::from_secs(5)
}
