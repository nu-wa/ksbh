use ksbh_core::config_types::CrossNamespaceSecretsPolicy;
use ksbh_types::{KsbhHashMap, KsbhMap};

pub struct ModulesController {
    client: kube::Client,
    namespace: Option<String>,
    cross_namespace_secrets: CrossNamespaceSecretsPolicy,
    pub secret_refs: KsbhMap<
        (ksbh_types::KsbhStr, ksbh_types::KsbhStr),
        kube::runtime::reflector::ObjectRef<ksbh_core::modules::ModuleConfiguration>,
    >,
    pub hosts: ksbh_core::KsbhArc<dyn ksbh_core::traits::RouterWrite>,
}

impl ModulesController {
    pub fn new(
        client: kube::Client,
        hosts: ksbh_core::KsbhArc<dyn ksbh_core::traits::RouterWrite>,
        namespace: Option<String>,
        cross_namespace_secrets: CrossNamespaceSecretsPolicy,
    ) -> Self {
        Self {
            client,
            namespace,
            cross_namespace_secrets,
            secret_refs: KsbhMap::new(),
            hosts,
        }
    }

    pub async fn run(self, mut shutdown: tokio::sync::watch::Receiver<bool>) {
        use futures::StreamExt;
        // Arc-wrap self first so the watcher closure and .run() share one map.
        let ctx: ::std::sync::Arc<ModulesController> = ::std::sync::Arc::new(self);
        let client = ctx.client.clone();
        // ModuleConfiguration is a cluster-scoped CRD (#[kube(namespaced = false)]),
        // so it can only be watched cluster-wide via Api::all. The namespace filter
        // does not apply to cluster-scoped resources.
        let modules_api =
            kube::Api::<ksbh_core::modules::ModuleConfiguration>::all(client.clone());

        // SAFETY: ctx is the same Arc passed to .run(...); the populate site
        // (fetch_and_update_module_secret) writes to this same map.
        let modules_secret_watcher = {
            let ctx = ctx.clone();
            move |secret: k8s_openapi::api::core::v1::Secret| {
                use kube::ResourceExt;

                let ns = ksbh_types::KsbhStr::from(secret.namespace().unwrap_or_default());
                let name = ksbh_types::KsbhStr::from(secret.name_any());

                ctx.secret_refs.get(&(ns, name)).map(|e| e.value().clone())
            }
        };

        let secrets_api = match &ctx.namespace {
            Some(ns) => {
                kube::Api::<k8s_openapi::api::core::v1::Secret>::namespaced(client.clone(), ns)
            }
            None => kube::Api::<k8s_openapi::api::core::v1::Secret>::all(client),
        };

        let stream = kube::runtime::Controller::new(modules_api, Default::default())
            .watches(
                secrets_api,
                Default::default(),
                modules_secret_watcher,
            )
            .graceful_shutdown_on(async move {
                let _ = shutdown.changed().await;
                tracing::debug!("Stopped modules controller");
            })
            .run(
                reconcile_modules,
                error_modules,
                ctx,
            );

        stream
            .for_each(|res| {
                match res {
                    Ok((obj, _)) => tracing::debug!("Reconcilied module: {}", obj.name),
                    Err(e) => {
                        tracing::error!(
                            "Modules controller stream error: error_type={:?}, error={}",
                            e,
                            e
                        );
                    }
                }
                futures::future::ready(())
            })
            .await;
        tracing::warn!("Modules controller task has exited the stream loop");
    }
}

async fn reconcile_modules(
    obj: ::std::sync::Arc<ksbh_core::modules::ModuleConfiguration>,
    ctx: ::std::sync::Arc<ModulesController>,
) -> Result<kube::runtime::controller::Action, super::controller_error::ControllerError> {
    use kube::ResourceExt;

    let name = obj.name_any();
    // ModuleConfiguration is cluster-scoped; always use Api::all.
    let api = kube::Api::<ksbh_core::modules::ModuleConfiguration>::all(ctx.client.clone());

    if let Some(action) = handle_module_deletion(&obj, &api, ctx.as_ref(), &name).await? {
        return Ok(action);
    }

    super::ensure_finalizer(&api, &*obj).await?;

    let mut cfg: KsbhHashMap<ksbh_types::KsbhStr, ksbh_types::KsbhStr> = KsbhHashMap::new();

    if let Some(config) = obj.spec.config.as_ref() {
        for (key, value) in config {
            cfg.insert(
                ksbh_types::KsbhStr::from(key.as_str()),
                ksbh_types::KsbhStr::from(value.as_str()),
            );
        }
    }

    let secret_not_found = fetch_and_update_module_secret(ctx.as_ref(), &obj, &mut cfg).await?;

    if secret_not_found {
        return Ok(kube::runtime::controller::Action::requeue(
            ::std::time::Duration::from_secs(30),
        ));
    }

    ctx.hosts.upsert_module(
        &name,
        obj.spec.global,
        ::std::sync::Arc::new(cfg).into(),
        obj.spec.clone(),
    );

    Ok(kube::runtime::controller::Action::requeue(
        ::std::time::Duration::from_secs(60 * 5),
    ))
}

async fn handle_module_deletion(
    obj: &ksbh_core::modules::ModuleConfiguration,
    api: &kube::Api<ksbh_core::modules::ModuleConfiguration>,
    ctx: &ModulesController,
    name: &str,
) -> Result<Option<kube::runtime::controller::Action>, super::controller_error::ControllerError> {
    use kube::Resource;

    if obj.meta().deletion_timestamp.is_some() {
        if let Some(secret_ref) = &obj.spec.secret_ref {
            let secret_namespace = secret_ref
                .namespace
                .clone()
                .unwrap_or_else(|| "default".to_string());
            if let Some(secret_name) = secret_ref.name.as_ref() {
                let key = (
                    ksbh_types::KsbhStr::from(secret_namespace.as_str()),
                    ksbh_types::KsbhStr::from(secret_name.as_str()),
                );
                ctx.secret_refs.remove(&key);
            }
        }
        ctx.hosts.delete_module_config(name);
        super::remove_finalizer(api, obj).await?;

        return Ok(Some(kube::runtime::controller::Action::await_change()));
    }

    Ok(None)
}

fn error_modules(
    obj: ::std::sync::Arc<ksbh_core::modules::ModuleConfiguration>,
    err: &super::controller_error::ControllerError,
    _ctx: ::std::sync::Arc<ModulesController>,
) -> kube::runtime::controller::Action {
    tracing::error!("Module: '{:?}', caused an error: '{}", obj, err);
    kube::runtime::controller::Action::requeue(::std::time::Duration::from_secs(30))
}

async fn fetch_and_update_module_secret(
    ctx: &ModulesController,
    obj: &ksbh_core::modules::ModuleConfiguration,
    cfg: &mut KsbhHashMap<ksbh_types::KsbhStr, ksbh_types::KsbhStr>,
) -> Result<bool, super::controller_error::ControllerError> {
    use kube::ResourceExt;

    let Some(secret_ref) = obj.spec.clone().secret_ref else {
        return Ok(false);
    };

    let secret_namespace = secret_ref
        .namespace
        .clone()
        .unwrap_or_else(|| "default".to_string());
    let secret_name = secret_ref.name.clone().unwrap_or_default();

    tracing::debug!(
        "Module '{}' has secret_ref: name='{}', namespace='{}'",
        obj.name_any(),
        secret_name,
        secret_namespace
    );

    let key = (
        ksbh_types::KsbhStr::from(secret_namespace.as_str()),
        ksbh_types::KsbhStr::from(secret_name.as_str()),
    );

    ctx.secret_refs
        .insert(key, kube::runtime::reflector::ObjectRef::from_obj(obj));

        let Some(ref secret_name) = secret_ref.name else {
            return Ok(false);
        };

        // crossNamespaceSecrets policy: when `deny` and the secret_ref
        // namespace differs from the ksbh's own, log and reject. The error
        // bubbles to `error_modules` which returns `Action::requeue(30s)`;
        // the finalizer added by `reconcile_modules::ensure_finalizer` is
        // not removed. The existing `ctx.secret_refs.insert` above is
        // preserved so future Secret changes re-trigger reconciliation of
        // this (still-denied) module; if the operator fixes the namespace,
        // the next reconcile will succeed.
        let module_name = obj.name_any();
        if let Err(e) = check_cross_namespace_secrets_policy(
            &module_name,
            ctx.namespace.as_deref(),
            &secret_ref,
            ctx.cross_namespace_secrets,
        ) {
            let (module, secret_name_log, secret_namespace_log, ksbh_namespace_log) = match &e {
                super::controller_error::ControllerError::CrossNamespaceSecretsDenied {
                    module,
                    secret_name,
                    secret_namespace,
                    ksbh_namespace,
                } => (
                    module.clone(),
                    secret_name.clone(),
                    secret_namespace.clone(),
                    ksbh_namespace.clone(),
                ),
                _ => unreachable!("check_cross_namespace_secrets_policy only returns CrossNamespaceSecretsDenied"),
            };
            tracing::error!(
                module = %module,
                secret_name = %secret_name_log,
                secret_namespace = %secret_namespace_log,
                ksbh_namespace = %ksbh_namespace_log,
                "ModuleConfiguration rejected: crossNamespaceSecrets=deny and \
                 secret_ref.namespace differs from ksbh's own namespace"
            );
            return Err(e);
        }

        let secret_api = kube::Api::<k8s_openapi::api::core::v1::Secret>::namespaced(
            ctx.client.clone(),
            &secret_namespace,
        );

    match secret_api.get(&secret_name).await {
        Ok(secret) => {
            let secret_data: Option<Vec<(::std::string::String, ::std::string::String)>> = secret
                .data
                .map(|data| {
                    data.into_iter()
                        .map(|(k, v)| {
                            (k, ::std::string::String::from_utf8_lossy(&v.0).into_owned())
                        })
                        .collect()
                })
                .or_else(|| {
                    secret
                        .string_data
                        .map(|s_data| s_data.into_iter().collect())
                });
            if let Some(ref data) = secret_data {
                for (key, value) in data {
                    cfg.insert(
                        ksbh_types::KsbhStr::from(key.as_str()),
                        ksbh_types::KsbhStr::from(value.as_str()),
                    );
                }
            }
            Ok(false)
        }

        Err(e) => {
            tracing::warn!(
                "Failed to get secret '{}/{}': {}",
                secret_namespace,
                secret_name,
                e
            );
            Ok(true)
        }
    }
}

/// Pure-function deny check for the `crossNamespaceSecrets` policy. Kept as
/// a free function so the unit tests in this file can drive it without a
/// kube client.
///
/// Behavior:
/// - `Allow` policy: always `Ok(())`.
/// - `Deny` policy + Mode A (ksbh namespace is `None`): always `Ok(())`.
///   Locked decision 6: there is no ksbh namespace to compare against, so
///   the policy is a no-op (effectively Allow).
/// - `Deny` policy + secret_ref namespace matches ksbh namespace: `Ok(())`.
/// - `Deny` policy + secret_ref namespace is `None`: treats it as
///   `"default"` (matches the secret-fetch path at L192-195).
/// - Otherwise: `Err(CrossNamespaceSecretsDenied { ... })` with the four
///   identifying fields populated for the log and the controller error.
fn check_cross_namespace_secrets_policy(
    module_name: &str,
    ksbh_namespace: Option<&str>,
    secret_ref: &k8s_openapi::api::core::v1::SecretReference,
    policy: CrossNamespaceSecretsPolicy,
) -> Result<(), super::controller_error::ControllerError> {
    if policy != CrossNamespaceSecretsPolicy::Deny {
        return Ok(());
    }
    let Some(ksbh_ns) = ksbh_namespace else {
        return Ok(());
    };
    let secret_ns = secret_ref.namespace.as_deref().unwrap_or("default");
    if secret_ns == ksbh_ns {
        return Ok(());
    }
    Err(super::controller_error::ControllerError::CrossNamespaceSecretsDenied {
        module: module_name.to_string(),
        secret_name: secret_ref.name.clone().unwrap_or_default(),
        secret_namespace: secret_ns.to_string(),
        ksbh_namespace: ksbh_ns.to_string(),
    })
}

// Compile-time guard: see ingress_controller/mod.rs for rationale.
const _: () = {
    const fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<ModulesController>();
};

#[cfg(test)]
mod tests {
    use super::check_cross_namespace_secrets_policy;
    use k8s_openapi::api::core::v1::SecretReference;
    use ksbh_core::config_types::CrossNamespaceSecretsPolicy;
    use ksbh_core::config_types::CrossNamespaceSecretsPolicy::{Allow, Deny};

    fn ref_with(ns: Option<&str>, name: Option<&str>) -> SecretReference {
        SecretReference {
            namespace: ns.map(::std::string::ToString::to_string),
            name: name.map(::std::string::ToString::to_string),
        }
    }

    #[test]
    fn allow_policy_never_denies() {
        // Allow + cross-namespace secret_ref → Ok
        assert!(check_cross_namespace_secrets_policy(
            "m1",
            Some("prod"),
            &ref_with(Some("other"), Some("s")),
            Allow,
        )
        .is_ok());
        // Allow + no ksbh namespace (Mode A) → Ok
        assert!(check_cross_namespace_secrets_policy(
            "m1", None, &ref_with(Some("x"), Some("s")), Allow,
        )
        .is_ok());
    }

    #[test]
    fn deny_with_matching_namespace_is_ok() {
        assert!(check_cross_namespace_secrets_policy(
            "m1",
            Some("prod"),
            &ref_with(Some("prod"), Some("s")),
            Deny,
        )
        .is_ok());
    }

    #[test]
    fn deny_with_cross_namespace_secret_ref_returns_error() {
        let err = check_cross_namespace_secrets_policy(
            "m1",
            Some("prod"),
            &ref_with(Some("other"), Some("my-secret")),
            Deny,
        )
        .expect_err("deny + cross-ns must error");
        match err {
            crate::provider::controller_error::ControllerError::CrossNamespaceSecretsDenied {
                module,
                secret_name,
                secret_namespace,
                ksbh_namespace,
            } => {
                assert_eq!(module, "m1");
                assert_eq!(secret_name, "my-secret");
                assert_eq!(secret_namespace, "other");
                assert_eq!(ksbh_namespace, "prod");
            }
            other => panic!("unexpected error variant: {other:?}"),
        }
    }

    #[test]
    fn deny_with_secret_ref_namespace_none_defaults_to_default_namespace() {
        // secret_ref.namespace = None → defaults to "default" via the
        // existing `unwrap_or_else(|| "default".to_string())` pattern in
        // fetch_and_update_module_secret. The deny helper takes the
        // SecretReference directly, so it sees `namespace: None` and
        // treats it as "default" (matching the secret-fetch path). A
        // ksbh in "prod" with such a ref is denied.
        let err = check_cross_namespace_secrets_policy(
            "m1",
            Some("prod"),
            &ref_with(None, Some("s")),
            Deny,
        )
        .expect_err("deny + secret_ns='default' + ksbh='prod' must error");
        match err {
            crate::provider::controller_error::ControllerError::CrossNamespaceSecretsDenied {
                secret_namespace,
                ksbh_namespace,
                ..
            } => {
                assert_eq!(secret_namespace, "default");
                assert_eq!(ksbh_namespace, "prod");
            }
            other => panic!("unexpected error variant: {other:?}"),
        }
    }

    #[test]
    fn deny_in_mode_a_ksbh_namespace_none_is_noop() {
        // Mode A (ksbh has no own namespace) + Deny + cross-namespace
        // secret_ref → Ok (no-op). Locked decision 6.
        assert!(check_cross_namespace_secrets_policy(
            "m1", None, &ref_with(Some("anything"), Some("s")), Deny,
        )
        .is_ok());
    }
}
