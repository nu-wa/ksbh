use ::std::sync::Arc;

use ksbh_modules_runtime::CompiledModule;

use crate::{
    certs::{CertificateDefinition, CertificateId},
    routing::{ModuleDefinition, ModuleSelection, RouteDefinition, RouteTargetDefinition},
};

use super::SourceId;

pub enum RuntimeUpdate {
    ReplaceSource(SourceDefinition),
    RemoveSource(SourceId),
    ReplaceCertificate(CertificateDefinition),
    RemoveCertificate(CertificateId),
    ReplaceModule(ModuleDefinition),
    RemoveModule { name: String },
    ReplaceComponent(Arc<CompiledModule>),
    RemoveComponent { mod_type: String },
}

#[derive(Debug, Clone)]
pub struct SourceDefinition {
    pub id: SourceId,
    pub order: u64,
    pub routes: Vec<RouteDefinition>,
    pub fallback: Option<FallbackDefinition>,
}

#[derive(Debug, Clone)]
pub struct FallbackDefinition {
    pub target: RouteTargetDefinition,
    pub modules: ModuleSelection,
}
