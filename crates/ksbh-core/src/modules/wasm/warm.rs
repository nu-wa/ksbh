use ::std::sync::Mutex;

use wasmtime::Store;

use tokio::sync::OwnedSemaphorePermit;

use ksbh_modules_runtime::KsbhModule;

use super::state::ModuleStoreState;

/// One instantiated guest that can serve another call. Fields drop in declaration order, so the
/// store is dropped before the pool slot is freed.
pub(super) struct WarmInstance {
    pub store: Store<ModuleStoreState>,
    /// `None` until the first call instantiates the component.
    pub module: Option<KsbhModule>,
    pub calls: u32,
    pub _slot: Option<OwnedSemaphorePermit>,
}

/// Instances of one compiled module waiting for their next call.
#[derive(Default)]
pub(super) struct IdleInstances(Mutex<Vec<WarmInstance>>);

impl IdleInstances {
    pub fn take(&self) -> Option<WarmInstance> {
        let Ok(mut list) = self.0.lock() else {
            return None;
        };
        list.pop()
    }

    /// Keeps the instance when the list has room. Returns it back otherwise.
    #[expect(
        clippy::result_large_err,
        reason = "the instance is handed back by value, boxing would allocate per call"
    )]
    pub fn give(&self, instance: WarmInstance, max_idle: usize) -> Result<(), WarmInstance> {
        let Ok(mut list) = self.0.lock() else {
            return Err(instance);
        };
        if list.len() >= max_idle {
            return Err(instance);
        }
        list.push(instance);
        Ok(())
    }
}
