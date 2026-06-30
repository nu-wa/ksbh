use ksbh_types::KsbhHashMap;

pub(super) struct NamespaceController {
    client: kube::Client,
    namespace: String,
    hosts: ksbh_core::KsbhArc<dyn ksbh_core::traits::RouterWrite>,
}

impl NamespaceController {
    pub fn new(
        client: kube::Client,
        hosts: ksbh_core::KsbhArc<dyn ksbh_core::traits::RouterWrite>,
        namespace: String,
    ) -> Self {
        Self {
            client,
            namespace,
            hosts,
        }
    }

    pub async fn run(self, mut shutdown: tokio::sync::watch::Receiver<bool>) {
        use futures::StreamExt;
        // Arc-wrap self so the reconcile closure and the .run() call share
        // one instance. Mirrors the pattern in module_controller.rs and
        // ingress_controller/mod.rs.
        let ctx: ::std::sync::Arc<NamespaceController> = ::std::sync::Arc::new(self);
        let client = ctx.client.clone();

        // Namespace is a cluster-scoped resource, so always use Api::all.
        let namespace_api =
            kube::Api::<k8s_openapi::api::core::v1::Namespace>::all(client);

        let stream = kube::runtime::Controller::new(namespace_api, Default::default())
            .graceful_shutdown_on(async move {
                let _ = shutdown.changed().await;
                tracing::debug!("Stopping namespace controller");
            })
            .run(
                reconcile_namespace,
                error_namespace,
                ctx,
            );

        stream
            .for_each(|res| {
                match res {
                    Ok((obj, _)) => tracing::debug!("Reconciled namespace: {}", obj.name),
                    Err(e) => tracing::error!(
                        "NamespaceController stream error: error_type={:?}, error={}",
                        e,
                        e
                    ),
                }
                futures::future::ready(())
            })
            .await;
        tracing::warn!("Namespace controller task has exited the stream loop");
    }
}

async fn reconcile_namespace(
    obj: ::std::sync::Arc<k8s_openapi::api::core::v1::Namespace>,
    ctx: ::std::sync::Arc<NamespaceController>,
) -> Result<kube::runtime::controller::Action, super::controller_error::ControllerError> {
    use kube::ResourceExt;

    let name = obj.name_any();
    // Only react to events for the ksbh's own namespace.
    if name != ctx.namespace {
        return Ok(kube::runtime::controller::Action::await_change());
    }

    let mut labels: KsbhHashMap<ksbh_types::KsbhStr, ksbh_types::KsbhStr> = KsbhHashMap::new();
    for (k, v) in obj.metadata.labels.clone().unwrap_or_default() {
        labels.insert(ksbh_types::KsbhStr::from(k), ksbh_types::KsbhStr::from(v));
    }

    ctx.hosts.update_ksbh_namespace_labels(labels);
    Ok(kube::runtime::controller::Action::await_change())
}

fn error_namespace(
    obj: ::std::sync::Arc<k8s_openapi::api::core::v1::Namespace>,
    err: &super::controller_error::ControllerError,
    _ctx: ::std::sync::Arc<NamespaceController>,
) -> kube::runtime::controller::Action {
    tracing::error!("Namespace: '{:?}', caused an error: '{}'", obj, err);
    kube::runtime::controller::Action::requeue(::std::time::Duration::from_secs(60))
}

// Compile-time guard: kube-rs requires the captured Arc<NamespaceController>
// to be Send + Sync. Mirrors ingress_controller/mod.rs:163-166 and
// module_controller.rs:262-264.
const _: () = {
    const fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<NamespaceController>();
};
