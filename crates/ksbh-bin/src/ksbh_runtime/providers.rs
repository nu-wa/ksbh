use ::std::{path::PathBuf, sync::Arc};

use pingora::{server::ShutdownWatch, services::ServiceReadyNotifier};

use ksbh_config_providers_file::FileProvider;
use ksbh_config_providers_kubernetes::KubeConfigProvider;
use ksbh_core::configuration::ProviderConfig;

use super::{KsbhRuntime, SharedRuntime};
use crate::runtime_health::{Component, ComponentState};

impl KsbhRuntime {
    pub(super) async fn run_file(
        &mut self,
        path: PathBuf,
        shared: &SharedRuntime,
        ready: ServiceReadyNotifier,
        shutdown: ShutdownWatch,
    ) {
        self.health
            .set(Component::Provider, ComponentState::Syncing);

        let mut provider = match FileProvider::new(&path) {
            Ok(provider) => provider,
            Err(error) => {
                return self
                    .fail(ready, &format!("file configuration is invalid: {error}"))
                    .await;
            }
        };

        if let Err(error) = provider.reload(&shared.state).await {
            return self
                .fail(ready, &format!("file configuration did not load: {error}"))
                .await;
        }

        ready.notify_ready();

        self.health.set(Component::Provider, ComponentState::Ready);
        provider.run(shared.state.clone(), shutdown).await;
    }

    pub(super) async fn run_kubernetes(
        &mut self,
        provider: ProviderConfig,
        shared: &SharedRuntime,
        ready: ServiceReadyNotifier,
        mut shutdown: ShutdownWatch,
    ) {
        let ProviderConfig::Kubernetes {
            watch_namespace,
            ingress_class,
            gateway_service,
            retry_interval,
        } = provider
        else {
            return;
        };

        self.health
            .set(Component::Provider, ComponentState::Syncing);

        let health = Arc::clone(&self.health);
        let on_ready = Arc::new(move |synced: bool| {
            let state = if synced {
                ComponentState::Ready
            } else {
                ComponentState::Syncing
            };
            health.set(Component::Provider, state);
        });

        let controller = match KubeConfigProvider::new(
            watch_namespace,
            ingress_class,
            gateway_service,
            retry_interval,
            shared.state.clone(),
            on_ready,
        )
        .await
        {
            Ok(controller) => controller,
            Err(error) => {
                return self
                    .fail(
                        ready,
                        &format!("kubernetes client creation failed: {error}"),
                    )
                    .await;
            }
        };

        // Listeners start once the client loads. Provider readiness waits for
        // the initial stores, reported through the callback.
        ready.notify_ready();

        // `run` restarts its own controllers and reports readiness through the callback.
        // Dropping the future at shutdown cancels its watches.
        tokio::select! {
            () = controller.run() => {}
            _ = shutdown.changed() => {}
        }
    }
}
