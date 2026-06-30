pub(super) mod controller_error;
pub(super) mod ingress_controller;
pub(super) mod module_controller;
pub(super) mod namespace_controller;

use ksbh_core::config_types::CrossNamespaceSecretsPolicy;

pub struct KubeConfigProvider(pub Option<String>, pub CrossNamespaceSecretsPolicy);

impl KubeConfigProvider {
    pub fn new(
        namespace: Option<String>,
        cross_namespace_secrets: CrossNamespaceSecretsPolicy,
    ) -> Self {
        Self(namespace, cross_namespace_secrets)
    }
}

impl Default for KubeConfigProvider {
    fn default() -> Self {
        Self::new(None, CrossNamespaceSecretsPolicy::default())
    }
}

#[async_trait::async_trait]
impl ksbh_core::config_provider::ConfigProvider for KubeConfigProvider {
    async fn emit(
        &self,
        router: ksbh_core::KsbhArc<dyn ksbh_core::traits::RouterWrite>,
        certs: ksbh_core::KsbhArc<dyn ksbh_core::traits::CertsWrite>,
        shutdown: pingora::server::ShutdownWatch,
    ) -> Result<(), ksbh_core::config_provider::ConfigProviderError> {
        let client = match kube::Client::try_default().await {
            Ok(c) => c,
            Err(e) => {
                tracing::error!(
                    "Failed to connect to Kubernetes: {}. Kubernetes config provider will not be available.",
                    e
                );
                return Ok(());
            }
        };

        // Mode B: seed ksbh namespace labels BEFORE spawning any controllers.
        // This eliminates the window where ingresses reconcile against an
        // empty ksbh_namespace_labels map. On any seed failure (including
        // 404 if the namespace does not exist), the pod will not start.
        if let Some(ns) = &self.0 {
            let namespace_api =
                kube::Api::<k8s_openapi::api::core::v1::Namespace>::all(client.clone());
            let ns_obj = namespace_api.get(ns).await.map_err(|e| {
                tracing::error!(
                    "Failed to fetch ksbh namespace '{}' for label seed: {}. Pod will not start. \
                     Use Mode A (unset config.kubernetes.namespace) if the namespace does not exist.",
                    ns, e
                );
                e
            })?;
            let mut labels: ksbh_types::KsbhHashMap<ksbh_types::KsbhStr, ksbh_types::KsbhStr> =
                ksbh_types::KsbhHashMap::new();
            for (k, v) in ns_obj.metadata.labels.clone().unwrap_or_default() {
                labels.insert(ksbh_types::KsbhStr::from(k), ksbh_types::KsbhStr::from(v));
            }
            router.update_ksbh_namespace_labels(labels);
            tracing::info!("Seeded ksbh namespace labels: namespace={}", ns);
        }

        let mut shutdown_rx = shutdown.clone();
        let shutdown_for_modules = shutdown.clone();
        let shutdown_for_ingress = shutdown.clone();
        let shutdown_for_namespace = shutdown.clone();

        let modules_controller = module_controller::ModulesController::new(
            client.clone(),
            router.clone(),
            self.0.clone(),
            self.1,
        );

        let modules_controller_handle = tokio::spawn(async move {
            let _ = modules_controller.run(shutdown_for_modules).await;
        });

        let ingress_controller = ingress_controller::IngressController::new(
            client.clone(),
            certs.clone(),
            router.clone(),
            self.0.clone(),
        );

        let ingress_controller_handle = tokio::spawn(async move {
            let _ = ingress_controller.run(shutdown_for_ingress).await;
        });

        // Mode B: spawn the namespace controller to keep the labels fresh
        // in response to MODIFIED events on the ksbh's own namespace.
        let namespace_controller_handle = self.0.as_ref().map(|ns| {
            let router = router.clone();
            let client = client.clone();
            let ns = ns.clone();
            tokio::spawn(async move {
                let controller = namespace_controller::NamespaceController::new(
                    client,
                    router,
                    ns,
                );
                let _ = controller.run(shutdown_for_namespace).await;
            })
        });

        tracing::debug!("Started kubernetes controllers");

        let namespace_future = async {
            match namespace_controller_handle {
                Some(h) => Some(h.await),
                None => None,
            }
        };

        tokio::select! {
            _ = shutdown_rx.changed() => {
                tracing::debug!("Stopping kubernetes background service");
            }
            res = modules_controller_handle => {
                tracing::debug!("Modules controller stopped: {:?}", res);
            }
            res = ingress_controller_handle => {
                tracing::debug!("Ingress controller stopped: {:?}", res);
            }
            res = namespace_future => {
                if let Some(r) = res {
                    tracing::debug!("Namespace controller stopped: {:?}", r);
                }
            }
        }

        tracing::debug!("Stopped kubernetes background service");

        Ok(())
    }
}

pub(super) async fn ensure_finalizer<T>(
    api: &kube::Api<T>,
    obj: &T,
) -> Result<(), controller_error::ControllerError>
where
    T: kube::Resource<DynamicType = ()>
        + kube::ResourceExt
        + ::std::clone::Clone
        + ::std::fmt::Debug
        + serde::de::DeserializeOwned,
{
    let meta = obj.meta();
    let name = obj.name_any();

    let has_finalizer = meta
        .finalizers
        .as_deref()
        .unwrap_or_default()
        .iter()
        .any(|f| f == ksbh_core::constants::KSBH_FINALIZER);

    if !has_finalizer {
        let patch = serde_json::json!({
            "apiVersion": T::api_version(&()),
            "kind": T::kind(&()),
            "metadata": {
                "name": name,
                "finalizers": [ksbh_core::constants::KSBH_FINALIZER],
            }
        });
        let pp = kube::api::PatchParams::apply("ksbh").force();

        api.patch(&name, &pp, &kube::api::Patch::Apply(&patch))
            .await?;
    }

    Ok(())
}

pub(super) async fn remove_finalizer<T>(
    api: &kube::Api<T>,
    obj: &T,
) -> Result<(), controller_error::ControllerError>
where
    T: kube::Resource
        + kube::ResourceExt
        + ::std::clone::Clone
        + ::std::fmt::Debug
        + serde::de::DeserializeOwned,
{
    let name = obj.name_any();

    let patch = serde_json::json!({
        "metadata": {
            "finalizers": null
        }
    });

    match api
        .patch(
            &name,
            &kube::api::PatchParams::default(),
            &kube::api::Patch::Merge(&patch),
        )
        .await
    {
        Ok(_) => Ok(()),
        Err(kube::Error::Api(ae)) if ae.code == 404 => {
            tracing::debug!(
                "remove_finalizer: object {} already deleted, treating as success",
                name
            );
            Ok(())
        }
        Err(e) => Err(e.into()),
    }
}
