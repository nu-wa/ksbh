use ::std::sync::Arc;

use ksbh_modules_runtime::{CompiledModule, prelude::ModuleConfig};

#[derive(Debug, Clone)]
pub struct ModuleChain(Arc<[Arc<ConfiguredModule>]>);

#[derive(Default, Debug, Clone)]
pub struct ModuleSelection {
    pub enabled: Vec<String>,
    pub disabled: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct ModuleDefinition {
    pub name: String,
    pub mod_type: String,
    pub weight: i32,
    pub global: bool,
    pub configuration: Vec<ModuleConfig>,
}

#[derive(Debug, Clone)]
pub struct ConfiguredModule {
    pub name: String,
    pub component: Arc<CompiledModule>,
    pub configuration: Arc<[ModuleConfig]>,
}

impl Default for ModuleChain {
    fn default() -> Self {
        Self(Arc::default())
    }
}

impl ModuleChain {
    pub fn new(modules: Vec<Arc<ConfiguredModule>>) -> Self {
        Self(modules.into())
    }
    pub fn as_slice(&self) -> &[Arc<ConfiguredModule>] {
        &self.0
    }
}
