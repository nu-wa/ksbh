pub(super) async fn reconcile_ingress(
    obj: ::std::sync::Arc<k8s_openapi::api::networking::v1::Ingress>,
    ctx: ::std::sync::Arc<super::IngressController>,
) -> Result<kube::runtime::controller::Action, crate::provider::controller_error::ControllerError> {
    use kube::ResourceExt;

    let name = obj.name_any();
    let namespace = obj.namespace().unwrap_or("default".into());
    let qualified_name = format!("{}/{}", namespace, name);
    let api = kube::Api::<k8s_openapi::api::networking::v1::Ingress>::namespaced(
        ctx.client.clone(),
        &namespace,
    );

    if let Some(action) = handle_deletion(&obj, &api, &ctx, &qualified_name, &namespace).await? {
        return Ok(action);
    }

    let spec = obj.spec.as_ref().ok_or_else(|| {
        crate::provider::controller_error::ControllerError::InvalidIngress(
            "Missing spec for ingress".into(),
        )
    })?;

    if spec
        .ingress_class_name
        .as_ref()
        .is_none_or(|name| name != ksbh_core::constants::INGRESS_CLASS_NAME)
    {
        return Ok(kube::runtime::controller::Action::await_change());
    }

    let rules = spec.rules.clone().ok_or_else(|| {
        crate::provider::controller_error::ControllerError::InvalidIngress(
            "No rules on ingress".into(),
        )
    })?;

    crate::provider::ensure_finalizer(&api, &*obj).await?;

    let annotations = super::annotations::Annotations::new(obj.metadata.annotations.as_ref())?;

    let tls = super::tls::collect_tls(ctx.as_ref(), &namespace, spec.tls.as_ref()).await?;

    // Mirror module_controller::fetch_and_update_module_secret: record every
    // (namespace, secret_name) -> ObjectRef<Ingress> mapping so the
    // secret_watcher secondary watcher can re-enqueue this Ingress on
    // Secret Modified events (cert rotation).
    // SAFETY: KsbhMap has a loud-failure Clone impl; never .clone() it.
    // The watcher closure in ingress_controller/mod.rs reads from
    // ctx.secret_refs — the same field this populate writes to.
    if let Some(tls_configs) = spec.tls.as_ref() {
        for tls in tls_configs {
            if let Some(secret_name) = tls.secret_name.as_deref() {
                ctx.secret_refs.insert(
                    (
                        ksbh_types::KsbhStr::from(namespace.as_str()),
                        ksbh_types::KsbhStr::from(secret_name),
                    ),
                    kube::runtime::reflector::ObjectRef::from_obj(&*obj),
                );
            }
        }
    }

    let hosts = super::rules::collect_rules(ctx.as_ref(), &namespace, &rules, &obj).await?;

    let ingress_data = ksbh_core::routing::IngressData {
        name: qualified_name,
        namespace: namespace.clone(),
        hosts: hosts.into(),
        tls: tls.into(),
        attached_modules: annotations
            .modules
            .iter()
            .map(|s| s.to_string())
            .collect::<Vec<_>>()
            .into(),
        excluded_modules: annotations
            .excluded_modules
            .iter()
            .map(|s| s.to_string())
            .collect::<Vec<_>>()
            .into(),
        peer_options: annotations.peer_options,
        modules: Vec::new().into(),
    };

    let router = ctx.hosts.clone();
    let certs = ctx.certs.clone();
    if let Err(e) = ksbh_core::routing::IngressRecipe::emit(&ingress_data, &*router, &*certs).await
    {
        tracing::error!("Failed to emit ingress '{}': {e}", ingress_data.name);
    }

    Ok(kube::runtime::controller::Action::requeue(
        tokio::time::Duration::from_secs(250),
    ))
}

async fn handle_deletion(
    obj: &k8s_openapi::api::networking::v1::Ingress,
    api: &kube::Api<k8s_openapi::api::networking::v1::Ingress>,
    ctx: &super::IngressController,
    name: &str,
    namespace: &str,
) -> Result<
    Option<kube::runtime::controller::Action>,
    crate::provider::controller_error::ControllerError,
> {
    use kube::Resource;

    if obj.meta().deletion_timestamp.is_some() {
        // Symmetric remove for every TLS Secret this Ingress referenced,
        // mirroring the insert in reconcile_ingress. Without this, the
        // secret_refs map grows unboundedly on Ingress churn.
        if let Some(tls_configs) = obj.spec.as_ref().and_then(|s| s.tls.as_ref()) {
            for tls in tls_configs {
                if let Some(secret_name) = tls.secret_name.as_deref() {
                    ctx.secret_refs.remove(&(
                        ksbh_types::KsbhStr::from(namespace),
                        ksbh_types::KsbhStr::from(secret_name),
                    ));
                }
            }
        }
        ctx.hosts.delete_ingress(name);
        crate::provider::remove_finalizer(api, obj).await?;

        return Ok(Some(kube::runtime::controller::Action::await_change()));
    }

    Ok(None)
}
