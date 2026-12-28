use ::std::{
    future::Future,
    sync::{Arc, OnceLock},
    time::Duration,
};

use async_trait::async_trait;
use pingora::{
    server::{ListenFds, ShutdownWatch},
    services::{ServiceReadyNotifier, ServiceWithDependents},
};
use tokio::{sync::oneshot, task::JoinSet};

use ksbh_core::{
    configuration::{Configuration, ProviderConfig},
    modules::wasm::ModuleRuntime,
    proxy::in_flight::InFlightRequests,
    runtime::RuntimeState,
    storage::{Storage, StorageKey, StorageMap},
};

use crate::{
    fatal::FatalSignal,
    runtime_health::{Component, ComponentState, RuntimeHealth},
    services::module_watcher,
};

mod providers;

const PROVIDER_RESTART_DELAY: Duration = Duration::from_secs(5);
const DRAIN_POLL_INTERVAL: Duration = Duration::from_millis(50);

/// Runs `start` until shutdown. Each start sets `started_state`; the task may move the component
/// on from there. An unexpected exit sets `failed_state` and restarts the task after
/// `PROVIDER_RESTART_DELAY`.
async fn supervise<F, Fut>(
    name: &'static str,
    component: Component,
    started_state: ComponentState,
    failed_state: ComponentState,
    health: Arc<RuntimeHealth>,
    mut shutdown: ShutdownWatch,
    start: F,
) where
    F: Fn() -> Fut,
    Fut: Future<Output = ()> + Send + 'static,
{
    loop {
        health.set(component, started_state);
        let mut task = tokio::spawn(start());

        tokio::select! {
            _ = shutdown.changed() => {
                task.abort();
                return;
            }
            result = &mut task => {
                tracing::error!("{name} stopped unexpectedly: {result:?}; restarting");
            }
        }

        health.set(component, failed_state);
        tokio::select! {
            _ = shutdown.changed() => return,
            _ = tokio::time::sleep(PROVIDER_RESTART_DELAY) => {}
        }
    }
}

pub type SharedCell = Arc<OnceLock<Arc<SharedRuntime>>>;

/// Runtime objects shared with the listener services after startup.
pub struct SharedRuntime {
    pub storage: Storage,
    pub in_flight: InFlightRequests,
    pub module_runtime: Arc<ModuleRuntime>,
    pub module_storage: Arc<StorageMap<StorageKey, Vec<u8>>>,
    pub clients: Arc<ksbh_core::clients::Clients>,
    pub state: Arc<RuntimeState>,
}

/// Owns startup, configuration providers, the module watcher, and the Wasm
/// epoch timer. Listener services wait for its readiness.
pub struct KsbhRuntime {
    config: Arc<Configuration>,
    shared: SharedCell,
    fatal: FatalSignal,
    health: Arc<RuntimeHealth>,
}

impl KsbhRuntime {
    pub fn new(
        config: Arc<Configuration>,
        shared: SharedCell,
        fatal: FatalSignal,
        health: Arc<RuntimeHealth>,
    ) -> Self {
        Self {
            config,
            shared,
            fatal,
            health,
        }
    }

    async fn build_shared(&self) -> anyhow::Result<SharedRuntime> {
        let storage = Storage::new(
            self.config.storage.postgres_url.as_deref(),
            self.config.storage.command_timeout,
            self.config.storage.max_connections,
        )
        .await?;
        let module_storage = Arc::new(StorageMap::new(
            self.config.storage.hot_ttl,
            self.config.storage.default_ttl,
            self.config.storage.max_ttl,
            self.config.storage.memory_max_entries,
            self.config.storage.memory_max_bytes,
            storage.clone(),
            self.config.storage.revalidate_after,
        ));
        let mut clients = ksbh_core::clients::Clients::new();
        clients.signals = ksbh_core::clients::Signals::new(
            self.config.proxy.ja4,
            self.config.proxy.asn_database.as_deref(),
        )?;
        let clients = Arc::new(clients);
        let module_runtime = Arc::new(ModuleRuntime::new(
            self.config.clone(),
            module_storage.clone(),
            clients.clone(),
        )?);
        let state = Arc::new(RuntimeState::new(module_runtime.clone()));

        Ok(SharedRuntime {
            storage,
            in_flight: InFlightRequests::default(),
            module_runtime,
            module_storage,
            clients,
            state,
        })
    }

    /// Raises the fatal signal, then keeps readiness unsent so listeners never start.
    async fn fail(&mut self, ready: ServiceReadyNotifier, error: &str) {
        self.fatal.raise(error);

        // Holding the notifier keeps dependent listeners waiting until Pingora stops.
        let _ready = ready;
        std::future::pending::<()>().await;
    }
}

#[async_trait]
impl ServiceWithDependents for KsbhRuntime {
    async fn start_service(
        &mut self,
        #[cfg(unix)] _fds: Option<ListenFds>,
        shutdown: ShutdownWatch,
        _listeners_per_fd: usize,
        ready: ServiceReadyNotifier,
    ) {
        let shared = match self.build_shared().await {
            Ok(shared) => Arc::new(shared),
            Err(error) => {
                return self
                    .fail(ready, &format!("runtime startup failed: {error}"))
                    .await;
            }
        };

        #[expect(clippy::let_underscore_must_use, reason = "set once per process")]
        let _ = self.shared.set(shared.clone());

        // Read everything from `self` before the provider future borrows it.
        let health = self.health.clone();
        let fatal = self.fatal.clone();
        let provider = self.config.provider.clone();
        let drain_budget = Duration::from_secs(
            self.config
                .server
                .grace_period_seconds
                .saturating_sub(self.config.server.graceful_shutdown_timeout_seconds),
        );

        // Producers stop on the shutdown watch. They run in one owned set.
        let mut tasks = JoinSet::new();
        let expiry_storage = shared.module_storage.clone();
        let expiry_interval = self.config.storage.expiry_interval;
        tasks.spawn(supervise(
            "expiry watcher",
            Component::Storage,
            ComponentState::Ready,
            ComponentState::Unavailable,
            self.health.clone(),
            shutdown.clone(),
            move || {
                let storage = expiry_storage.clone();
                async move {
                    let mut save = tokio::time::interval(Duration::from_secs(1));
                    save.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
                    let mut expire = tokio::time::interval_at(
                        tokio::time::Instant::now() + expiry_interval,
                        expiry_interval,
                    );
                    expire.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
                    loop {
                        tokio::select! {
                            _ = save.tick() => storage.save_new_entries().await,
                            _ = expire.tick() => storage.expire_hot_entries().await,
                        }
                    }
                }
            },
        ));

        let health_snapshots = shared.state.snapshots();
        let mut health_shutdown = shutdown.clone();
        tasks.spawn(async move {
            let mut tick = tokio::time::interval(Duration::from_secs(1));
            tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            loop {
                tokio::select! {
                    _ = health_shutdown.changed() => return,
                    _ = tick.tick() => {
                        let snapshot = health_snapshots.load_full();
                        snapshot.check_upstream_health().await;
                    }
                }
            }
        });

        let modules_directory = self.config.modules.modules_directory.clone();
        let modules_runtime = shared.module_runtime.clone();
        let modules_state = shared.state.clone();
        let modules_shutdown = shutdown.clone();
        let modules_health = self.health.clone();
        tasks.spawn(supervise(
            "module watcher",
            Component::Modules,
            ComponentState::Syncing,
            ComponentState::Degraded,
            self.health.clone(),
            shutdown.clone(),
            move || {
                module_watcher::run(
                    modules_directory.clone(),
                    modules_runtime.clone(),
                    modules_state.clone(),
                    modules_health.clone(),
                    modules_shutdown.clone(),
                )
            },
        ));

        // The epoch timer makes Wasm timeouts fire. Its loss is fatal: modules would
        // never time out. It keeps running through the drain and stops after the flush.
        self.health.set(Component::WasmEpoch, ComponentState::Ready);
        let (epoch_stop, epoch_stop_rx) = oneshot::channel::<()>();
        let epoch_runtime = shared.module_runtime.clone();
        let mut epoch = tokio::spawn(async move {
            tokio::select! {
                () = epoch_runtime.run_epoch_timer() => {}
                _ = epoch_stop_rx => {}
            }
        });

        let provider_done = async {
            match provider {
                ProviderConfig::File { path } => {
                    self.run_file(path, &shared, ready, shutdown.clone()).await;
                }
                kubernetes @ ProviderConfig::Kubernetes { .. } => {
                    // The Kubernetes provider's future is large; keep it off the stack.
                    Box::pin(self.run_kubernetes(kubernetes, &shared, ready, shutdown.clone()))
                        .await;
                }
            }
        };
        tokio::pin!(provider_done);

        tokio::select! {
            () = &mut provider_done => {}
            _ = &mut epoch => {
                health.set(Component::WasmEpoch, ComponentState::Unavailable);
                fatal.raise("wasm epoch timer stopped");
                // Keep the provider and its readiness notifier alive until Pingora stops.
                std::future::pending::<()>().await;
            }
        }

        // The provider returns only at shutdown. Readiness goes false first.
        health.set(Component::Provider, ComponentState::Stopping);
        health.set(Component::Storage, ComponentState::Stopping);
        health.set(Component::WasmEpoch, ComponentState::Stopping);

        while tasks.join_next().await.is_some() {}

        let deadline = tokio::time::Instant::now() + drain_budget;
        while shared.in_flight.current() > 0 && tokio::time::Instant::now() < deadline {
            tokio::time::sleep(DRAIN_POLL_INTERVAL).await;
        }
        let remaining = shared.in_flight.current();
        if remaining > 0 {
            tracing::warn!(remaining, "drain deadline reached with requests in flight");
        }

        shared.module_storage.save_new_entries().await;

        #[expect(
            clippy::let_underscore_must_use,
            reason = "the epoch task may already have exited"
        )]
        let _ = epoch_stop.send(());
        #[expect(
            clippy::let_underscore_must_use,
            reason = "only waiting for the task to end"
        )]
        let _ = epoch.await;
    }

    fn name(&self) -> &str {
        "ksbh_runtime"
    }
}
