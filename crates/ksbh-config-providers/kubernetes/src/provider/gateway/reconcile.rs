use ::std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

use gateway_api::{
    gatewayclasses::GatewayClass,
    gateways::{
        Gateway, GatewayListenersAllowedRoutesNamespacesFrom, GatewayStatusAddresses,
        GatewayStatusListeners,
    },
    referencegrants::ReferenceGrant,
};
use k8s_openapi::api::core::v1::{Namespace, Secret, Service};
use ksbh_core::{
    constants,
    runtime::{SourceDefinition, SourceId},
};
use kube::{
    Api,
    api::{ListParams, Patch, PatchParams},
    runtime::controller::Action,
};

use super::{Context, certificates, listeners, status};
use crate::provider::{
    error::ReconcileError,
    shared::{self, ObjectKey},
};

/// Whether KSBH handles Gateways of `class_name`: that GatewayClass names
/// KSBH's controller. Also marks such a class `Accepted` when it is not yet.
pub(super) async fn class_handled(ctx: &Context, class_name: &str) -> Result<bool, kube::Error> {
    let class_api = Api::<GatewayClass>::all(ctx.client.clone());
    let Some(class) = class_api.get_opt(class_name).await? else {
        return Ok(false);
    };

    if class.spec.controller_name != constants::KSBH_GATEWAY_CONTROLLER {
        return Ok(false);
    }

    let previous = class
        .status
        .as_ref()
        .and_then(|status| status.conditions.as_deref())
        .unwrap_or_default();
    let accepted = status::condition(
        "Accepted",
        true,
        "Accepted",
        "",
        class.metadata.generation,
        previous,
    );

    if !previous.contains(&accepted) {
        let mut conditions: Vec<_> = previous
            .iter()
            .filter(|condition| condition.type_ != "Accepted")
            .cloned()
            .collect();
        conditions.push(accepted);
        let patch = serde_json::json!({ "status": { "conditions": conditions } });
        class_api
            .patch_status(class_name, &PatchParams::default(), &Patch::Merge(&patch))
            .await?;
    }

    Ok(true)
}

/// Publishes the certificates of a Gateway whose GatewayClass names KSBH's
/// controller and reports its listeners in its status, and removes what KSBH
/// published for any other Gateway.
pub(super) async fn reconcile(
    gateway: Arc<Gateway>,
    ctx: Arc<Context>,
) -> Result<Action, ReconcileError> {
    let Some(namespace) = gateway.metadata.namespace.clone() else {
        tracing::warn!("Gateway without namespace; ignoring");
        return Ok(Action::await_change());
    };
    let Some(name) = gateway.metadata.name.clone() else {
        tracing::warn!("Gateway without name; ignoring");
        return Ok(Action::await_change());
    };
    let key: ObjectKey = (namespace.clone(), name.clone());

    if !class_handled(&ctx, &gateway.spec.gateway_class_name).await? {
        shared::withdraw(&ctx.runtime, &ctx.applied, &key).await?;
        return Ok(Action::await_change());
    }

    let Some(uid) = gateway.metadata.uid.clone() else {
        tracing::warn!(gateway = %name, "Gateway without UID; ignoring");
        return Ok(Action::await_change());
    };
    let source = SourceId::new(format!("kubernetes:gateway:{namespace}/{name}:{uid}"));

    // Older Gateways win conflicts, so a missing or pre-epoch timestamp sorts last.
    let order = gateway
        .metadata
        .creation_timestamp
        .as_ref()
        .and_then(|timestamp| u64::try_from(timestamp.0.as_millisecond()).ok())
        .unwrap_or(u64::MAX);

    // A Secret in another namespace needs a ReferenceGrant there that allows
    // Gateways from this namespace; without one it is refused.
    let mut secrets = BTreeMap::new();
    let mut refused = BTreeSet::new();
    let mut grants: BTreeMap<String, Vec<ReferenceGrant>> = BTreeMap::new();

    for (secret_namespace, secret_name) in certificates::secret_refs(&gateway) {
        let key = certificates::secret_key(&gateway, secret_namespace, secret_name);
        if secrets.contains_key(&key)
            || refused.contains(&(secret_namespace.to_string(), secret_name.to_string()))
        {
            continue;
        }

        if secret_namespace != namespace {
            let watched = ctx
                .watch_namespace
                .as_deref()
                .is_none_or(|watched| watched == secret_namespace);
            if watched && ctx.reference_grants && !grants.contains_key(secret_namespace) {
                let grant_api: Api<ReferenceGrant> =
                    Api::namespaced(ctx.client.clone(), secret_namespace);
                let found = grant_api.list(&ListParams::default()).await?.items;
                grants.insert(secret_namespace.to_string(), found);
            }
            let namespace_grants = grants.get(secret_namespace).map(Vec::as_slice);
            let allowed = super::granted(
                namespace_grants.unwrap_or_default(),
                "Gateway",
                &namespace,
                "Secret",
                secret_name,
            );
            if !allowed {
                refused.insert((secret_namespace.to_string(), secret_name.to_string()));
                continue;
            }
        }

        let secret_api: Api<Secret> = Api::namespaced(ctx.client.clone(), secret_namespace);
        secrets.insert(key, secret_api.get_opt(secret_name).await?);
    }

    let certificates = certificates::definitions(&source, order, &gateway, &secrets, &refused);

    // Routes come from HTTPRoutes. The Gateway's source only carries its certificates.
    let source = SourceDefinition {
        id: source,
        order,
        routes: Vec::new(),
        fallback: None,
    };

    let published = shared::publish(&ctx.runtime, &ctx.applied, key, source, certificates);

    if let Err(err) = published.await {
        tracing::warn!(
            gateway = %name,
            namespace = %namespace,
            error = %err,
            "runtime rejected Gateway; keeping its last valid state"
        );
    }

    let generation = gateway.metadata.generation;
    let previous_status = gateway.status.as_ref();
    let previous_listeners = previous_status
        .and_then(|status| status.listeners.as_deref())
        .unwrap_or_default();

    // Namespace labels matter only to listeners that select namespaces.
    let selects_namespaces = gateway.spec.listeners.iter().any(|listener| {
        listener
            .allowed_routes
            .as_ref()
            .and_then(|allowed| allowed.namespaces.as_ref())
            .and_then(|namespaces| namespaces.from.as_ref())
            == Some(&GatewayListenersAllowedRoutesNamespacesFrom::Selector)
    });
    let mut namespace_labels = BTreeMap::new();

    if selects_namespaces {
        let all = ListParams::default();

        for found in Api::<Namespace>::all(ctx.client.clone()).list(&all).await? {
            if let Some(found_name) = found.metadata.name {
                namespace_labels.insert(found_name, found.metadata.labels.unwrap_or_default());
            }
        }
    }

    let listeners = listeners::statuses(
        &gateway,
        &secrets,
        &refused,
        &ctx.all_routes(),
        &namespace_labels,
        ctx.grpc_routes.is_some(),
    );

    let previous = previous_status
        .and_then(|status| status.conditions.as_deref())
        .unwrap_or_default();
    let condition_true = |listener: &GatewayStatusListeners, type_: &str| {
        listener
            .conditions
            .iter()
            .any(|condition| condition.type_ == type_ && condition.status == "True")
    };
    let programmed = listeners
        .iter()
        .any(|listener| condition_true(listener, "Programmed"));
    // A Gateway with some invalid listeners is still Accepted, unless none is.
    let accepted = listeners
        .iter()
        .any(|listener| condition_true(listener, "Accepted"));
    let all_valid = listeners.iter().all(|listener| {
        condition_true(listener, "Accepted") && condition_true(listener, "ResolvedRefs")
    });
    let accepted_reason = if all_valid {
        "Accepted"
    } else {
        "ListenersNotValid"
    };
    let mut conditions = vec![
        status::condition(
            "Accepted",
            accepted,
            accepted_reason,
            "",
            generation,
            previous,
        ),
        status::condition(
            "Programmed",
            programmed,
            if programmed { "Programmed" } else { "Invalid" },
            "",
            generation,
            previous,
        ),
    ];
    // Conditions someone else wrote are kept.
    conditions.extend(
        previous
            .iter()
            .filter(|condition| !matches!(condition.type_.as_str(), "Accepted" | "Programmed"))
            .cloned(),
    );

    // The load balancer addresses of KSBH's Service, or its cluster IPs.
    let mut addresses = Vec::new();
    if let Some((service_namespace, service_name)) = &ctx.gateway_service {
        let service_api: Api<Service> = Api::namespaced(ctx.client.clone(), service_namespace);
        let service = service_api.get_opt(service_name).await?;
        let ingress = service.as_ref().and_then(|service| {
            service
                .status
                .as_ref()?
                .load_balancer
                .as_ref()?
                .ingress
                .as_ref()
        });
        for entry in ingress.into_iter().flatten() {
            if let Some(ip) = &entry.ip {
                addresses.push(("IPAddress", ip.clone()));
            } else if let Some(hostname) = &entry.hostname {
                addresses.push(("Hostname", hostname.clone()));
            }
        }
        if addresses.is_empty() {
            let spec = service.as_ref().and_then(|service| service.spec.as_ref());
            let cluster_ips = spec
                .and_then(|spec| spec.cluster_ips.clone())
                .unwrap_or_default();
            for ip in cluster_ips.into_iter().filter(|ip| ip != "None") {
                addresses.push(("IPAddress", ip));
            }
        }
    }
    let addresses: Vec<GatewayStatusAddresses> = addresses
        .into_iter()
        .map(|(kind, value)| GatewayStatusAddresses {
            r#type: Some(kind.to_string()),
            value,
        })
        .collect();
    let previous_addresses = previous_status
        .and_then(|status| status.addresses.as_deref())
        .unwrap_or_default();

    // Writing an unchanged status would wake this reconcile again for nothing.
    if previous != conditions.as_slice()
        || previous_listeners != listeners.as_slice()
        || previous_addresses != addresses.as_slice()
    {
        // Pinned to the version read, so a status another controller wrote since
        // is never overwritten: the write fails and is read again.
        let patch = serde_json::json!({
            "metadata": { "resourceVersion": gateway.metadata.resource_version },
            "status": { "addresses": addresses, "conditions": conditions, "listeners": listeners }
        });
        let gateway_api: Api<Gateway> = Api::namespaced(ctx.client.clone(), &namespace);
        match gateway_api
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
