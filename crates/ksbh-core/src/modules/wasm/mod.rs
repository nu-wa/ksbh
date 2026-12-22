use ksbh_modules_runtime::{
    KsbhModulePre,
    prelude::{Capability, ModuleError, ModuleMetadata},
};

use state::ModuleStoreState;
use warm::IdleInstances;

mod database;
mod files;
mod logging;
mod outbound;
pub(crate) mod runtime;
mod state;
mod warm;

pub use runtime::ModuleRuntime;
pub use state::ModuleSession;

#[derive(Debug, thiserror::Error)]
pub enum ModuleRuntimeError {
    #[error("module error '{0:?}'")]
    ModuleError(#[from] ModuleError),
    #[error("wasmtime error '{0}'")]
    WasmtimeError(#[from] wasmtime::Error),
    #[error("invalid metadata '{0}'")]
    InvalidMetadata(String),
    #[error("module invocation timed out")]
    Timeout,
    #[error("module requires capability '{0:?}' but its configuration does not grant it")]
    MissingCapabilityGrant(Capability),
    #[error("module configuration grants globally forbidden capability '{0:?}'")]
    CapabilityNotAllowed(Capability),
    #[error("component imports capability '{0:?}' but does not declare it")]
    UndeclaredCapability(Capability),

    #[error("the module needs a database: set storage.postgres_url")]
    NoDatabase,

    #[error("component has unsupported import '{0}'")]
    UnsupportedImport(String),
}

#[derive(Clone)]
pub struct CompiledModule {
    pub metadata: ModuleMetadata,
    path: ::std::path::PathBuf,
    pre_instantiation_module_plan: KsbhModulePre<ModuleStoreState>,
    /// Shared by clones of this module, so a hot reload starts with an empty list.
    idle: ::std::sync::Arc<IdleInstances>,
}

impl CompiledModule {
    fn new(
        path: impl Into<::std::path::PathBuf>,
        pre_instantiation_module_plan: KsbhModulePre<ModuleStoreState>,
        metadata: ModuleMetadata,
    ) -> Self {
        Self {
            path: path.into(),
            pre_instantiation_module_plan,
            metadata,
            idle: ::std::sync::Arc::default(),
        }
    }
}

impl ::std::fmt::Debug for CompiledModule {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "CompiledModule ({:?}) {:?}", self.path, self.metadata)
    }
}
