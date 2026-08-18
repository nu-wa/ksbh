use ::std::path::PathBuf;

use serde::Deserialize;

#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum ProviderConfig {
    File {
        path: PathBuf,
    },

    Kubernetes {
        watch_namespace: Option<String>,

        ingress_class: String,

        cross_namespace_secrets: CrossNamespaceSecretsPolicy,
    },
}

#[derive(Debug, Clone, Copy, Default, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CrossNamespaceSecretsPolicy {
    #[default]
    Allow,
    Deny,
}

impl Default for ProviderConfig {
    fn default() -> Self {
        Self::Kubernetes {
            watch_namespace: None,
            ingress_class: crate::constants::KSBH_INGRESS_CLASS.to_string(),
            cross_namespace_secrets: CrossNamespaceSecretsPolicy::Allow,
        }
    }
}
