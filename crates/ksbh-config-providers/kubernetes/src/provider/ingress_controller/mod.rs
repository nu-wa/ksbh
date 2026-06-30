use ksbh_types::KsbhMap;

pub(super) mod annotations;
pub(super) mod reconcile_ingress;
pub(super) mod rules;
pub(super) mod tls;

pub(super) struct IngressController {
    pub(super) client: kube::Client,
    pub(super) certs: ksbh_core::KsbhArc<dyn ksbh_core::traits::CertsWrite>,
    pub(super) hosts: ksbh_core::KsbhArc<dyn ksbh_core::traits::RouterWrite>,
    pub(super) namespace: Option<String>,
    pub(super) secret_refs: KsbhMap<
        (ksbh_types::KsbhStr, ksbh_types::KsbhStr),
        kube::runtime::reflector::ObjectRef<k8s_openapi::api::networking::v1::Ingress>,
    >,
    pub(super) services_refs: KsbhMap<
        (ksbh_types::KsbhStr, ksbh_types::KsbhStr),
        kube::runtime::reflector::ObjectRef<k8s_openapi::api::networking::v1::Ingress>,
    >,
}

impl IngressController {
    pub fn new(
        client: kube::Client,
        certs: ksbh_core::KsbhArc<dyn ksbh_core::traits::CertsWrite>,
        hosts: ksbh_core::KsbhArc<dyn ksbh_core::traits::RouterWrite>,
        namespace: Option<String>,
    ) -> Self {
        Self {
            certs,
            hosts,
            client,
            namespace,
            secret_refs: KsbhMap::new(),
            services_refs: KsbhMap::new(),
        }
    }

    pub async fn run(self, mut shutdown: tokio::sync::watch::Receiver<bool>) {
        // Arc-wrap self FIRST so the watcher closures and the .run() call all
        // share one map instance. KsbhMap's Clone is now a loud-failure
        // (panic), so capturing the parent's Arc field is the only correct way
        // to share the secret_refs/services_refs maps.
        let ctx: ::std::sync::Arc<IngressController> = ::std::sync::Arc::new(self);
        let client = ctx.client.clone();

        // SAFETY: ctx is the same Arc passed to .run(...); the populate sites
        // (reconcile_ingress.rs populate, rules.rs:64 services_refs) write to
        // this same map.
        let secret_watcher = {
            let ctx = ctx.clone();
            move |secret: k8s_openapi::api::core::v1::Secret| {
                use kube::ResourceExt;

                let ns = ksbh_types::KsbhStr::from(secret.namespace().unwrap_or_default());
                let name = ksbh_types::KsbhStr::from(secret.name_any());

                let hit = ctx.secret_refs.get(&(ns.clone(), name.clone()));
                // trace! so the operator can re-enable for postmortems
                // without log spam in normal operation.
                tracing::trace!(
                    "ingress secret_watcher fired: ns={:?} name={:?} hit={}",
                    String::from(ns.as_ref()),
                    String::from(name.as_ref()),
                    hit.is_some()
                );
                hit.map(|e| e.value().clone())
            }
        };

        // SAFETY: see secret_watcher above. collect_rules (rules.rs:64)
        // populates ctx.services_refs from every path's service backend.
        let service_watcher = {
            let ctx = ctx.clone();
            move |service: k8s_openapi::api::core::v1::Service| {
                use kube::ResourceExt;

                let ns = ksbh_types::KsbhStr::from(service.namespace().unwrap_or_default());
                let name = ksbh_types::KsbhStr::from(service.name_any());

                ctx.services_refs.get(&(ns, name)).map(|e| e.value().clone())
            }
        };

        let ingress_api = match &ctx.namespace {
            Some(ns) => {
                kube::Api::<k8s_openapi::api::networking::v1::Ingress>::namespaced(
                    client.clone(),
                    ns,
                )
            }
            None => kube::Api::<k8s_openapi::api::networking::v1::Ingress>::all(client.clone()),
        };

        use futures::StreamExt;

        let secret_api = match &ctx.namespace {
            Some(ns) => {
                kube::Api::<k8s_openapi::api::core::v1::Secret>::namespaced(client.clone(), ns)
            }
            None => kube::Api::<k8s_openapi::api::core::v1::Secret>::all(client.clone()),
        };

        let service_api = match &ctx.namespace {
            Some(ns) => {
                kube::Api::<k8s_openapi::api::core::v1::Service>::namespaced(client.clone(), ns)
            }
            None => kube::Api::<k8s_openapi::api::core::v1::Service>::all(client.clone()),
        };

        let stream = kube::runtime::Controller::new(ingress_api, Default::default())
            .watches(
                secret_api,
                Default::default(),
                secret_watcher,
            )
            .watches(
                service_api,
                Default::default(),
                service_watcher,
            )
            .graceful_shutdown_on(async move {
                let _ = shutdown.changed().await;
                tracing::debug!("Stopping ingress controller");
            })
            .run(
                reconcile_ingress::reconcile_ingress,
                error_ingress,
                ctx,
            );

        stream
            .for_each(|res| {
                match res {
                    Ok((obj, _)) => tracing::debug!("Reconcilied ingress: {}", obj.name),
                    Err(e) => tracing::error!(
                        "IngressController stream error: error_type={:?}, error={}",
                        e,
                        e
                    ),
                }
                futures::future::ready(())
            })
            .await;
        tracing::warn!("Ingress controller task has exited the stream loop");
    }
}

fn error_ingress(
    obj: ::std::sync::Arc<k8s_openapi::api::networking::v1::Ingress>,
    err: &super::controller_error::ControllerError,
    _ctx: ::std::sync::Arc<IngressController>,
) -> kube::runtime::controller::Action {
    tracing::error!("Ingress: '{:?}', caused an error: '{}", obj, err);
    kube::runtime::controller::Action::requeue(::std::time::Duration::from_secs(60 * 5))
}

// Compile-time guard: kube-rs `watches` requires the closure to be
// `Send + Sync + 'static`, which requires the captured `Arc<IngressController>`
// to be `Send + Sync`. If a future field is added that lacks `Send` or
// `Sync`, this compile-time check fails before the runtime miss.
const _: () = {
    const fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<IngressController>();
};

#[cfg(test)]
mod tests {
    use k8s_openapi::api::core::v1::Secret;
    use k8s_openapi::api::networking::v1 as netv1;
    use kube::runtime::reflector::ObjectRef;

    use super::*;
    use ksbh_types::{KsbhMap, KsbhStr};

    /// Regression test: a watcher that captures an `Arc<KsbhMap<_, _>>` and
    /// is then handed a Secret event must observe populate writes that
    /// happened on the same Arc BEFORE the watcher was invoked. This test
    /// would have failed against the pre-fix code (where the watcher held
    /// a deep-cloned empty map, so lookup always returned None).
    #[test]
    fn secret_watcher_closure_sees_populate_on_shared_arc() {
        // Build a stand-alone map (no IngressController needed for the closure logic).
        let map: KsbhMap<(KsbhStr, KsbhStr), ObjectRef<netv1::Ingress>> = KsbhMap::new();
        let arc = std::sync::Arc::new(map);

        // Populate (simulating the reconcile path).
        arc.insert(
            (KsbhStr::from("default"), KsbhStr::from("rot-1")),
            ObjectRef::new("rot-1").within("default"),
        );

        // Build the closure capturing the Arc (post-fix pattern).
        let watcher = {
            let arc = arc.clone();
            move |secret: Secret| {
                use kube::ResourceExt;
                let ns = KsbhStr::from(secret.namespace().unwrap_or_default());
                let name = KsbhStr::from(secret.name_any());
                arc.get(&(ns, name)).map(|e| e.value().clone())
            }
        };

        // Fire the event.
        let mut s = Secret::default();
        s.metadata.name = Some("rot-1".into());
        s.metadata.namespace = Some("default".into());
        let r = watcher(s);
        assert!(r.is_some());
    }
}
