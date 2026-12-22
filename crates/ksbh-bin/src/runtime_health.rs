use ::std::sync::{Mutex, PoisonError};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ComponentState {
    Starting,
    Syncing,
    Ready,
    Degraded,
    Unavailable,
    Stopping,
}

#[derive(Clone, Copy)]
pub enum Component {
    Provider,
    Storage,
    Modules,
    WasmEpoch,
}

struct Components {
    provider: ComponentState,
    storage: Option<ComponentState>,
    modules: ComponentState,
    wasm_epoch: ComponentState,
}

/// Lifecycle and component state shared by the runtime and the probe handlers.
/// It holds no routes, hostnames, or error text.
pub struct RuntimeHealth {
    components: Mutex<Components>,
}

impl ComponentState {
    fn as_str(self) -> &'static str {
        match self {
            Self::Starting => "starting",
            Self::Syncing => "syncing",
            Self::Ready => "ready",
            Self::Degraded => "degraded",
            Self::Unavailable => "unavailable",
            Self::Stopping => "stopping",
        }
    }
}

impl RuntimeHealth {
    /// `storage` is reported only when Postgres is configured.
    pub fn new(storage: bool) -> Self {
        Self {
            components: Mutex::new(Components {
                provider: ComponentState::Starting,
                storage: storage.then_some(ComponentState::Starting),
                modules: ComponentState::Starting,
                wasm_epoch: ComponentState::Starting,
            }),
        }
    }

    pub fn set(&self, component: Component, state: ComponentState) {
        let mut components = self
            .components
            .lock()
            .unwrap_or_else(PoisonError::into_inner);

        match component {
            Component::Provider => components.provider = state,
            Component::Storage => components.storage = components.storage.map(|_| state),
            Component::Modules => components.modules = state,
            Component::WasmEpoch => components.wasm_epoch = state,
        }
    }

    /// Returns whether the proxy is ready, and the probe body. Modules are
    /// reported but do not gate readiness: a failing module is degraded, not a dead proxy.
    /// Neither does Postgres once KSBH has connected to it: every instance shares it, so
    /// leaving the Service when it is away would take down every site, also the ones that
    /// never use storage. It is reported as unavailable and the status as degraded.
    pub fn report(&self, storage_reachable: bool) -> (bool, serde_json::Value) {
        let components = self
            .components
            .lock()
            .unwrap_or_else(PoisonError::into_inner);

        let storage = components.storage.map(|state| {
            if storage_reachable {
                state
            } else {
                ComponentState::Unavailable
            }
        });
        let mut entries = vec![
            ("provider", components.provider),
            ("modules", components.modules),
            ("wasm_epoch", components.wasm_epoch),
        ];
        if let Some(storage) = storage {
            entries.push(("storage", storage));
        }

        let gating = [
            Some(components.provider),
            Some(components.wasm_epoch),
            // Whether it was ever connected, not whether it answers right now.
            components.storage,
        ];
        // Modules do not gate readiness once scanned, but the first scan must finish: until
        // then routes that list a module would serve without it.
        let modules_scanned = !matches!(
            components.modules,
            ComponentState::Starting | ComponentState::Syncing
        );
        let ready = modules_scanned
            && gating
                .iter()
                .flatten()
                .all(|state| *state == ComponentState::Ready);
        let status = if entries
            .iter()
            .any(|(_, state)| *state == ComponentState::Stopping)
        {
            "stopping"
        } else if ready
            && (components.modules == ComponentState::Degraded
                || storage == Some(ComponentState::Unavailable))
        {
            "degraded"
        } else if ready {
            "ready"
        } else if entries
            .iter()
            .any(|(_, state)| *state == ComponentState::Unavailable)
        {
            "unavailable"
        } else if entries
            .iter()
            .any(|(_, state)| *state == ComponentState::Syncing)
        {
            "syncing"
        } else {
            "starting"
        };

        let components: serde_json::Map<String, serde_json::Value> = entries
            .into_iter()
            .map(|(name, state)| (name.to_string(), state.as_str().into()))
            .collect();

        (
            ready,
            serde_json::json!({ "status": status, "components": components }),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ready_health() -> RuntimeHealth {
        let health = RuntimeHealth::new(false);
        health.set(Component::Provider, ComponentState::Ready);
        health.set(Component::WasmEpoch, ComponentState::Ready);
        health
    }

    #[test]
    fn not_ready_until_the_first_module_scan_finishes() {
        let health = ready_health();
        health.set(Component::Modules, ComponentState::Syncing);

        let (ready, body) = health.report(true);

        assert!(!ready);
        assert_eq!(body["status"], "syncing");

        health.set(Component::Modules, ComponentState::Ready);

        assert!(health.report(true).0);
    }

    #[test]
    fn storage_going_away_does_not_take_the_proxy_out_of_service() {
        let health = RuntimeHealth::new(true);
        health.set(Component::Provider, ComponentState::Ready);
        health.set(Component::WasmEpoch, ComponentState::Ready);
        health.set(Component::Modules, ComponentState::Ready);
        assert!(!health.report(true).0, "it never connected");
        health.set(Component::Storage, ComponentState::Ready);

        let (ready, body) = health.report(false);

        assert!(ready);
        assert_eq!(body["status"], "degraded");
        assert_eq!(body["components"]["storage"], "unavailable");
    }

    #[test]
    fn a_degraded_module_watcher_does_not_block_readiness() {
        let health = ready_health();
        health.set(Component::Modules, ComponentState::Degraded);

        let (ready, body) = health.report(true);

        assert!(ready);
        assert_eq!(body["status"], "degraded");
    }
}
