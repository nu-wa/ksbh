use ::std::sync::Arc;

use crate::{
    certs::Certificates,
    routing::{ModuleChain, RouteTable, ServiceTarget},
};

pub struct RuntimeSnapshot {
    pub routes: RouteTable,
    pub modules: ModuleChain,
    /// Every configured module, used to dispatch `{modules.callback_path}{name}/callback`.
    pub callback_modules: ModuleChain,
    pub certificates: Certificates,
    pub service_targets: Arc<[Arc<ServiceTarget>]>,
}

impl Default for RuntimeSnapshot {
    fn default() -> Self {
        Self {
            routes: RouteTable::new(vec![], None),
            modules: ModuleChain::default(),
            callback_modules: ModuleChain::default(),
            certificates: Certificates::default(),
            service_targets: Arc::default(),
        }
    }
}

impl RuntimeSnapshot {
    pub async fn check_upstream_health(&self) {
        // Concurrently, so a backend that takes its time to fail does not delay the others.
        let mut probes = tokio::task::JoinSet::new();
        for target in self.service_targets.iter() {
            let target = Arc::clone(target);
            probes.spawn(async move { target.check_health().await });
        }
        probes.join_all().await;
    }
}
