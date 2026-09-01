use ::std::sync::Arc;

use crate::{
    certs::Certificates,
    routing::{ModuleChain, RouteTable, ServiceTarget},
};

pub struct RuntimeSnapshot {
    pub routes: RouteTable,
    pub modules: ModuleChain,
    pub certificates: Certificates,
    pub service_targets: Arc<[Arc<ServiceTarget>]>,
}

impl Default for RuntimeSnapshot {
    fn default() -> Self {
        Self {
            routes: RouteTable::new(vec![], None),
            modules: ModuleChain::default(),
            certificates: Certificates::default(),
            service_targets: Arc::default(),
        }
    }
}
