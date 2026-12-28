use ::std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

use gateway_api::{
    backendtlspolicies::{
        BackendTlsPolicy, BackendTlsPolicyStatusAncestors,
        BackendTlsPolicyStatusAncestorsAncestorRef,
    },
    gateways::Gateway,
};
use k8s_openapi::api::core::v1::{ConfigMap, Secret};
use kube::{
    Api, Resource,
    api::{ListParams, Patch, PatchParams},
    runtime::{controller::Action, reflector::ObjectRef},
};

use ksbh_core::constants;

use super::{Context, attach, reconcile::class_handled, status, translate};
use crate::provider::error::ReconcileError;

/// Most ancestors a policy status may list.
const MAX_ANCESTORS: usize = 16;

/// Reports in a BackendTLSPolicy's status, for each of KSBH's Gateways with a
/// route to a Service the policy targets, whether KSBH follows the policy.
pub(super) async fn reconcile(
    policy: Arc<BackendTlsPolicy>,
    ctx: Arc<Context>,
) -> Result<Action, ReconcileError> {
    let (Some(namespace), Some(name)) = (
        policy.metadata.namespace.clone(),
        policy.metadata.name.clone(),
    ) else {
        return Ok(Action::await_change());
    };
    let targets = |service_namespace: &str, service: &str| {
        service_namespace == namespace
            && policy.spec.target_refs.iter().any(|target| {
                target.group.is_empty() && target.kind == "Service" && target.name == service
            })
    };

    // KSBH's Gateways that route to a targeted Service, by namespace and name.
    let mut ancestors = BTreeSet::new();

    // Whether each GatewayClass met names KSBH's controller.
    let mut classes: BTreeMap<String, bool> = BTreeMap::new();

    for route in ctx.all_routes() {
        if !translate::service_names(&route).any(|(ns, service)| targets(ns, service)) {
            continue;
        }
        for parent in route.spec.parent_refs.iter().flatten() {
            let Some((gateway_namespace, gateway_name)) = attach::parent_gateway(&route, parent)
            else {
                continue;
            };
            let reference = ObjectRef::<Gateway>::new(gateway_name).within(gateway_namespace);
            let Some(gateway) = ctx.gateways.get(&reference) else {
                continue;
            };
            let class = &gateway.spec.gateway_class_name;
            let ours = match classes.get(class) {
                Some(ours) => *ours,
                None => {
                    let ours = class_handled(&ctx, class).await?;
                    classes.insert(class.clone(), ours);
                    ours
                }
            };
            if ours {
                ancestors.insert((gateway_namespace.to_string(), gateway_name.to_string()));
            }
        }
    }

    // An older policy for the same Service and port wins, as in `translate`.
    let policy_api: Api<BackendTlsPolicy> = Api::namespaced(ctx.client.clone(), &namespace);
    let mut policies = policy_api.list(&ListParams::default()).await?.items;
    policies.sort_by_key(|other| {
        let created = other.metadata.creation_timestamp.as_ref();
        (created.map(|time| time.0), other.metadata.name.clone())
    });
    let older = policies
        .iter()
        .take_while(|other| other.metadata.name.as_deref() != Some(name.as_str()));
    let mut taken = BTreeSet::new();
    for other in older {
        for target in &other.spec.target_refs {
            taken.insert((&target.name, &target.section_name));
        }
    }
    let conflicted = policy
        .spec
        .target_refs
        .iter()
        .all(|target| taken.contains(&(&target.name, &target.section_name)));

    let cas = ca_bundles(
        &ctx.client,
        &namespace,
        ::std::slice::from_ref(policy.as_ref()),
    )
    .await?;

    // (Accepted, its reason, ResolvedRefs, its reason, message)
    let outcome = match translate::policy_tls(&policy, &cas) {
        Ok(_) if conflicted => (
            false,
            "Conflicted",
            true,
            "ResolvedRefs",
            "an older BackendTLSPolicy targets the same Services".to_string(),
        ),
        Ok(_) => (true, "Accepted", true, "ResolvedRefs", String::new()),
        Err(refusal) => {
            let message = format!("{refusal}; its backends answer 500");
            match refusal {
                translate::Refusal::Unsupported(_) => {
                    (false, "Invalid", true, "ResolvedRefs", message)
                }
                // Accepted while one reference is valid, as the Gateway API asks.
                translate::Refusal::InvalidReferences {
                    reason, none_valid, ..
                } if none_valid => (false, "NoValidCACertificate", false, reason, message),
                translate::Refusal::InvalidReferences { reason, .. } => {
                    (true, "Accepted", false, reason, message)
                }
            }
        }
    };

    let generation = policy.metadata.generation;
    let previous_ancestors = policy
        .status
        .as_ref()
        .map(|status| status.ancestors.as_slice())
        .unwrap_or_default();
    let mut ours = Vec::new();

    for (gateway_namespace, gateway_name) in ancestors.into_iter().take(MAX_ANCESTORS) {
        let ancestor_ref = BackendTlsPolicyStatusAncestorsAncestorRef {
            group: Some(Gateway::group(&()).to_string()),
            kind: Some(Gateway::kind(&()).to_string()),
            name: gateway_name,
            namespace: Some(gateway_namespace),
            ..Default::default()
        };
        let previous = previous_ancestors
            .iter()
            .find(|entry| {
                entry.controller_name == constants::KSBH_GATEWAY_CONTROLLER
                    && entry.ancestor_ref == ancestor_ref
            })
            .map(|entry| entry.conditions.as_slice())
            .unwrap_or_default();
        let (accepted, accepted_reason, resolved, resolved_reason, message) = &outcome;
        let accepted_message = if *accepted { "" } else { message.as_str() };
        let resolved_message = if *resolved { "" } else { message.as_str() };

        ours.push(BackendTlsPolicyStatusAncestors {
            ancestor_ref,
            conditions: vec![
                status::condition(
                    "Accepted",
                    *accepted,
                    accepted_reason,
                    accepted_message,
                    generation,
                    previous,
                ),
                status::condition(
                    "ResolvedRefs",
                    *resolved,
                    resolved_reason,
                    resolved_message,
                    generation,
                    previous,
                ),
            ],
            controller_name: constants::KSBH_GATEWAY_CONTROLLER.to_string(),
        });
    }

    // Entries other controllers wrote are kept as they are.
    let (previous_ours, mut ancestors): (Vec<_>, Vec<_>) = previous_ancestors
        .iter()
        .cloned()
        .partition(|entry| entry.controller_name == constants::KSBH_GATEWAY_CONTROLLER);

    // Writing an unchanged status would wake this reconcile again for nothing.
    if previous_ours != ours {
        ancestors.extend(ours);
        // Pinned to the version read, so a status another controller wrote since
        // is never overwritten: the write fails and is read again.
        let patch = serde_json::json!({
            "metadata": { "resourceVersion": policy.metadata.resource_version },
            "status": { "ancestors": ancestors },
        });
        match policy_api
            .patch_status(&name, &PatchParams::default(), &Patch::Merge(&patch))
            .await
        {
            Err(kube::Error::Api(response)) if response.code == 409 => {
                return Ok(Action::requeue(::std::time::Duration::from_millis(200)));
            }
            result => {
                result?;
            }
        }
    }

    Ok(Action::await_change())
}

/// The BackendTLSPolicies of each of `namespaces`, with the ConfigMaps and
/// Secrets that hold their CAs. They sit next to the Services they target. The
/// oldest policy wins a conflict, then the name.
pub(super) async fn by_namespace(
    ctx: &Context,
    namespaces: impl Iterator<Item = &String>,
) -> Result<BTreeMap<String, translate::BackendTls>, kube::Error> {
    let mut found_by_namespace = BTreeMap::new();

    for namespace in namespaces {
        let policy_api: Api<BackendTlsPolicy> = Api::namespaced(ctx.client.clone(), namespace);
        let mut found = policy_api.list(&ListParams::default()).await?.items;
        found.sort_by(|left, right| {
            let key = |policy: &BackendTlsPolicy| {
                let created = policy.metadata.creation_timestamp.as_ref();
                (created.map(|time| time.0), policy.metadata.name.clone())
            };
            key(left).cmp(&key(right))
        });

        let cas = ca_bundles(&ctx.client, namespace, &found).await?;

        found_by_namespace.insert(
            namespace.clone(),
            translate::BackendTls {
                policies: found,
                cas,
            },
        );
    }

    Ok(found_by_namespace)
}

/// The `ca.crt` of each ConfigMap and Secret in `namespace` that `policies`
/// name, by kind and name. Nothing else of a Secret is kept.
pub(super) async fn ca_bundles(
    client: &kube::Client,
    namespace: &str,
    policies: &[BackendTlsPolicy],
) -> Result<BTreeMap<(String, String), String>, kube::Error> {
    let config_map_api: Api<ConfigMap> = Api::namespaced(client.clone(), namespace);
    let secret_api: Api<Secret> = Api::namespaced(client.clone(), namespace);
    let references: BTreeSet<(&str, &str)> = policies
        .iter()
        .flat_map(|policy| policy.spec.validation.ca_certificate_refs.iter().flatten())
        .filter(|reference| reference.group.is_empty())
        .map(|reference| (reference.kind.as_str(), reference.name.as_str()))
        .collect();
    let mut cas = BTreeMap::new();

    for (kind, name) in references {
        let pem = match kind {
            "ConfigMap" => config_map_api
                .get_opt(name)
                .await?
                .and_then(|config_map| config_map.data?.remove("ca.crt")),
            "Secret" => secret_api
                .get_opt(name)
                .await?
                .and_then(|secret| secret.data?.remove("ca.crt"))
                .and_then(|pem| String::from_utf8(pem.0).ok()),
            _ => None,
        };
        if let Some(pem) = pem {
            cas.insert((kind.to_string(), name.to_string()), pem);
        }
    }

    Ok(cas)
}
