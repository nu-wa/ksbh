use ::std::sync::Arc;

use k8s_openapi::api::core::v1::{Namespace, Secret};
use ksbh_core::{
    modules::{ModuleConfiguration, ModuleConfigurationSpec},
    routing::{ModuleConfig, ModuleDefinition, modules::parse_capabilities},
    runtime::RuntimeUpdate,
};
use kube::{
    Api,
    core::{Selector, SelectorExt},
    runtime::controller::Action,
};

use super::ModuleContext;
use crate::provider::error::ReconcileError;

/// What one `ModuleConfiguration` means for the runtime.
enum Outcome {
    Apply(ModuleDefinition),
    Remove,
    /// Structural problem: keep the module's last valid state.
    Reject(String),
}

pub(crate) async fn reconcile(
    module: Arc<ModuleConfiguration>,
    ctx: Arc<ModuleContext>,
) -> Result<Action, ReconcileError> {
    let Some(name) = module.metadata.name.clone() else {
        tracing::warn!("ModuleConfiguration without name; ignoring");
        return Ok(Action::await_change());
    };

    let outcome = outcome(&name, &module.spec, &ctx).await;

    // A global module runs on every route. When it cannot be loaded and there is no earlier state
    // to keep, it is published without a component, so its failure policy applies instead of
    // traffic passing without it.
    let global = module.spec.global || module.spec.enforced;
    let definition = match &outcome {
        Ok(Outcome::Apply(definition)) => Some(definition.clone()),
        Ok(Outcome::Remove) => None,
        Ok(Outcome::Reject(reason)) => {
            tracing::warn!(
                module = %name,
                reason = %reason,
                "ModuleConfiguration rejected; keeping its last valid state"
            );
            (global && !ctx.applied.lock().await.contains(&name))
                .then(|| unavailable(&name, &module.spec))
        }
        Err(_) => (global && !ctx.applied.lock().await.contains(&name))
            .then(|| unavailable(&name, &module.spec)),
    };

    if let Some(definition) = definition {
        let mut applied = ctx.applied.lock().await;

        match ctx
            .runtime
            .apply(vec![RuntimeUpdate::ReplaceModule(definition)])
            .await
        {
            Ok(()) => {
                applied.insert(name.clone());
            }
            Err(err) => {
                tracing::warn!(
                    module = %name,
                    error = %err,
                    "runtime rejected ModuleConfiguration; keeping its last valid state"
                );
            }
        }
    }

    if matches!(outcome?, Outcome::Remove) {
        remove_module(&ctx, &name).await?;
    }

    Ok(Action::await_change())
}

/// A definition that names no module type, so no component is ever loaded for it.
fn unavailable(name: &str, spec: &ModuleConfigurationSpec) -> ModuleDefinition {
    ModuleDefinition {
        name: name.to_string(),
        mod_type: String::new(),
        weight: spec.weight,
        global: spec.global || spec.enforced,
        enforced: spec.enforced,
        configuration: Vec::new(),
        capabilities: Vec::new(),
        failure_policy: None,
    }
}

/// Removes a module from the runtime. Called on delete, on a selector mismatch,
/// on a confirmed Secret deletion, and by the sweep.
pub(super) async fn remove_module(ctx: &ModuleContext, name: &str) -> Result<(), ReconcileError> {
    let mut applied = ctx.applied.lock().await;

    ctx.runtime
        .apply(vec![RuntimeUpdate::RemoveModule {
            name: name.to_string(),
        }])
        .await?;
    applied.remove(name);

    Ok(())
}

async fn outcome(
    name: &str,
    spec: &ModuleConfigurationSpec,
    ctx: &ModuleContext,
) -> Result<Outcome, ReconcileError> {
    // `namespaceSelector` applies to the labels of the KSBH namespace. A missing selector matches
    // every KSBH instance.
    if let Some(selector) = spec.namespace_selector.clone() {
        let selector = match Selector::try_from(selector) {
            Ok(selector) => selector,
            Err(error) => {
                return Ok(Outcome::Reject(format!(
                    "invalid namespaceSelector: {error}"
                )));
            }
        };
        // Read from the API: a cache can lag behind the event that started this reconcile.
        let labels = Api::<Namespace>::all(ctx.client.clone())
            .get_opt(&ctx.ksbh_namespace)
            .await?
            .and_then(|namespace| namespace.metadata.labels)
            .unwrap_or_default();
        if !selector.matches(&labels) {
            return Ok(Outcome::Remove);
        }
    }

    let capabilities = match parse_capabilities(&spec.capabilities) {
        Ok(capabilities) => capabilities,
        Err(capability) => {
            return Ok(Outcome::Reject(format!(
                "unknown capability `{capability}`"
            )));
        }
    };

    let mut values = spec.config.clone().unwrap_or_default();

    if let Some(secret_ref) = &spec.secret_ref {
        let namespace = secret_ref.namespace.as_deref().unwrap_or_default();
        let secret_name = secret_ref.name.as_deref().unwrap_or_default();
        if namespace.is_empty() || secret_name.is_empty() {
            return Ok(Outcome::Reject(
                "secretRef needs both a namespace and a name".to_string(),
            ));
        }
        if ctx
            .watch_namespace
            .as_deref()
            .is_some_and(|watched| watched != namespace)
        {
            return Ok(Outcome::Reject(format!(
                "secretRef.namespace `{namespace}` is outside the watched namespace"
            )));
        }

        let secret_api: Api<Secret> = Api::namespaced(ctx.client.clone(), namespace);
        // A confirmed absence removes the module, or makes a global one unavailable; transient
        // errors retry.
        let Some(secret) = secret_api.get_opt(secret_name).await? else {
            return Ok(match spec.global || spec.enforced {
                true => Outcome::Apply(unavailable(name, spec)),
                false => Outcome::Remove,
            });
        };

        // Secret values win over `spec.config` for the same key.
        for (key, value) in secret.data.iter().flatten() {
            let Ok(text) = ::std::str::from_utf8(&value.0) else {
                return Ok(Outcome::Reject(format!(
                    "secret key `{key}` is not valid UTF-8"
                )));
            };
            values.insert(key.clone(), text.to_string());
        }
    }

    let configuration = values
        .into_iter()
        .map(|(name, value)| ModuleConfig { name, value })
        .collect();

    Ok(Outcome::Apply(ModuleDefinition {
        name: name.to_string(),
        mod_type: spec.r#type.clone(),
        weight: spec.weight,
        global: spec.global || spec.enforced,
        enforced: spec.enforced,
        configuration,
        capabilities,
        failure_policy: None,
    }))
}
