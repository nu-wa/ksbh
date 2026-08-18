use ::std::path::PathBuf;

use serde::Deserialize;

use crate::constants;

#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ModuleRuntimeConfig {
    pub internal_url: String,
    pub modules_directory: PathBuf,
}

impl Default for ModuleRuntimeConfig {
    fn default() -> Self {
        Self {
            internal_url: constants::KSBH_INTERNAL_MODULE_URL.into(),
            modules_directory: "/app/modules".into(),
        }
    }
}
