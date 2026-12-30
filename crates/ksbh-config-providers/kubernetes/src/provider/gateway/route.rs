use ::std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

use gateway_api::{
    gateways::Gateway,
    httproutes::{HttpRoute, HttpRouteStatusParents, HttpRouteStatusParentsParentRef},
    referencegrants::ReferenceGrant,
};
use k8s_openapi::api::core::v1::{Namespace, Service};
use ksbh_core::{
    constants,
    modules::ModuleConfiguration,
    routing::RouteScheme,
    runtime::{SourceDefinition, SourceId},
};
use kube::{
    Api,
    api::{ListParams, Patch, PatchParams},
    runtime::controller::Action,
};

use super::{
    Context, attach, exclusions,
    grpc::{self, RouteObject},
    policy,
    reconcile::class_handled,
    status, translate,
};
use crate::provider::{
    error::ReconcileError,
    shared::{self, ObjectKey},
};

/// Publishes the routes of an HTTPRoute, or of a GRPCRoute as the HTTPRoute it
/// amounts to, on the listeners of KSBH's Gateways it attaches to, removes
/// them when it attaches to none, and reports the result in the route's status
/// for each of KSBH's Gateways.
pub(super) async fn reconcile<K: RouteObject>(
    route: Arc<K>,
    ctx: Arc<Context>,
) -> Result<Action, ReconcileError> {
    let kind = K::kind(&());
    let Some(http_route) = route.as_http() else {
        tracing::warn!(kind = %kind, "route cannot be read; ignoring");
        return Ok(Action::await_change());
    };
    let route: &HttpRoute = &http_route;
    let Some(namespace) = route.metadata.namespace.clone() else {
        tracing::warn!(kind = %kind, "route without namespace; ignoring");
        return Ok(Action::await_change());
    };
    let Some(name) = route.metadata.name.clone() else {
        tracing::warn!(kind = %kind, "route without name; ignoring");
        return Ok(Action::await_change());
    };
    // A GRPCRoute and an HTTPRoute can share a name.
    let key: ObjectKey = (
        namespace.clone(),
        if grpc::route_kind(route) == "HTTPRoute" {
            name.clone()
        } else {
            format!("grpc/{name}")
        },
    );
    // Hostnames of every listener the route attaches to, `None` for a listener
    // without one, and the outcome for each parentRef to one of KSBH's Gateways.
    let mut listener_hostnames = Vec::new();
    let mut outcomes = Vec::new();

    // Listeners can select the namespaces they take routes from by label.
    let namespace_labels = Api::<Namespace>::all(ctx.client.clone())
        .get_opt(&namespace)
        .await?
        .and_then(|found| found.metadata.labels)
        .unwrap_or_default();

    for parent in route.spec.parent_refs.iter().flatten() {
        let Some((parent_namespace, parent_name)) = attach::parent_gateway(route, parent) else {
            continue;
        };
        let watched = ctx
            .watch_namespace
            .as_deref()
            .is_none_or(|watched| watched == parent_namespace);

        if !watched {
            continue;
        }

        let gateway_api: Api<Gateway> = Api::namespaced(ctx.client.clone(), parent_namespace);
        let Some(gateway) = gateway_api.get_opt(parent_name).await? else {
            continue;
        };

        if !class_handled(&ctx, &gateway.spec.gateway_class_name).await? {
            continue;
        }

        let outcome =
            attach::listeners(route, parent, &gateway, &namespace_labels).map(|listeners| {
                listener_hostnames.extend(listeners.iter().map(|listener| {
                    let scheme = if listener.protocol == "HTTPS" {
                        RouteScheme::Https
                    } else {
                        RouteScheme::Http
                    };
                    (listener.hostname.clone(), scheme)
                }));
            });
        outcomes.push((parent, outcome));
    }

    // Read from the API, not from a cache, as for Ingresses. A Service in
    // another namespace needs a ReferenceGrant there that allows HTTPRoutes
    // from this namespace; without one it is refused and answers 500.
    let mut services: BTreeMap<String, BTreeMap<String, Service>> = BTreeMap::new();
    let mut grants: BTreeMap<String, Vec<ReferenceGrant>> = BTreeMap::new();
    let mut refused = BTreeSet::new();
    let mut fetched = BTreeSet::new();

    for (service_namespace, service_name) in translate::service_names(route) {
        if !fetched.insert((service_namespace, service_name)) {
            continue;
        }

        if service_namespace != namespace {
            let watched = ctx
                .watch_namespace
                .as_deref()
                .is_none_or(|watched| watched == service_namespace);

            if !watched || !ctx.reference_grants {
                refused.insert((service_namespace, service_name));
                continue;
            }

            if !grants.contains_key(service_namespace) {
                let grant_api: Api<ReferenceGrant> =
                    Api::namespaced(ctx.client.clone(), service_namespace);
                let found = grant_api.list(&ListParams::default()).await?.items;
                grants.insert(service_namespace.to_string(), found);
            }

            let namespace_grants = grants.get(service_namespace).map(Vec::as_slice);
            let allowed = super::granted(
                namespace_grants.unwrap_or_default(),
                kind.as_ref(),
                &namespace,
                "Service",
                service_name,
            );

            if !allowed {
                refused.insert((service_namespace, service_name));
                continue;
            }
        }

        let service_api: Api<Service> = Api::namespaced(ctx.client.clone(), service_namespace);

        if let Some(service) = service_api.get_opt(service_name).await? {
            services
                .entry(service_namespace.to_string())
                .or_default()
                .insert(service_name.to_string(), service);
        }
    }

    let backend_tls = if ctx.backend_tls_policies {
        policy::by_namespace(&ctx, services.keys()).await?
    } else {
        BTreeMap::new()
    };

    let route_hostnames = route.spec.hostnames.as_deref().unwrap_or_default();
    let hosts = translate::hosts(route_hostnames, &listener_hostnames);
    let mut skipped = Vec::new();
    // Set when the runtime refuses the routes, for example for a conflict.
    let mut rejected = None;

    if hosts.is_empty() {
        shared::withdraw(&ctx.runtime, &ctx.route_applied, &key).await?;
    } else {
        let Some(uid) = route.metadata.uid.clone() else {
            tracing::warn!(route = %name, "HTTPRoute without UID; ignoring");
            return Ok(Action::await_change());
        };

        // Older routes win conflicts, so a missing or pre-epoch timestamp sorts last.
        let order = route
            .metadata
            .creation_timestamp
            .as_ref()
            .and_then(|timestamp| u64::try_from(timestamp.0.as_millisecond()).ok())
            .unwrap_or(u64::MAX);

        let (routes, skipped_rules) =
            translate::routes(route, &namespace, &hosts, &services, &backend_tls);
        skipped = skipped_rules;

        if !skipped.is_empty() {
            tracing::warn!(route = %name, namespace = %namespace, ?skipped, "HTTPRoute rules skipped");
        }

        // Routes created in the same second tie on `order`, and the runtime then
        // compares ids. Gateway API breaks that tie by `{namespace}/{name}`, so
        // the uid follows `#`, which sorts before every character of a name.
        let source = SourceDefinition {
            id: SourceId::new(format!(
                "kubernetes:{}:{namespace}/{name}#{uid}",
                kind.to_lowercase()
            )),
            order,
            routes,
            fallback: None,
        };
        let published = shared::publish(&ctx.runtime, &ctx.route_applied, key, source, Vec::new());

        if let Err(err) = published.await {
            tracing::warn!(
                route = %name,
                namespace = %namespace,
                error = %err,
                "runtime rejected HTTPRoute; keeping its last valid state"
            );
            rejected = Some(format!(
                "KSBH rejected the route and keeps serving its last valid state: {err}"
            ));
        }
    }

    // The first backendRef that cannot be resolved names the ResolvedRefs reason.
    let mut resolved = (true, "ResolvedRefs", String::new());

    for backend in route
        .spec
        .rules
        .iter()
        .flatten()
        .flat_map(|rule| rule.backend_refs.iter().flatten())
    {
        if translate::static_backend(backend) {
            continue;
        }

        let service = backend.group.as_deref().is_none_or(str::is_empty)
            && backend.kind.as_deref().is_none_or(|kind| kind == "Service");
        let backend_namespace = backend.namespace.as_deref().unwrap_or(&namespace);
        let reference = (backend_namespace, backend.name.as_str());
        let found = services
            .get(backend_namespace)
            .is_some_and(|known| known.contains_key(&backend.name));
        let failure = match (service, refused.contains(&reference), found) {
            (false, _, _) => ("InvalidKind", "is not a Service"),
            (true, true, _) => (
                "RefNotPermitted",
                "is in another namespace and no ReferenceGrant allows it",
            ),
            (true, false, false) => ("BackendNotFound", "does not exist"),
            (true, false, true) => continue,
        };
        resolved = (
            false,
            failure.0,
            format!("backendRef {} {}", backend.name, failure.1),
        );
        break;
    }

    // The ModuleConfigurations are read only for a route that excludes modules.
    let modules: BTreeMap<String, bool> = if exclusions::excluded_modules(route) != Ok(Vec::new()) {
        let api: Api<ModuleConfiguration> = Api::all(ctx.client.clone());
        let found = api.list(&ListParams::default()).await?.items;
        found
            .into_iter()
            .filter_map(|module| Some((module.metadata.name?, module.spec.enforced)))
            .collect()
    } else {
        BTreeMap::new()
    };

    let generation = route.metadata.generation;
    let previous_parents = route
        .status
        .as_ref()
        .map(|status| status.parents.as_slice())
        .unwrap_or_default();

    // Entries other controllers wrote are kept as they are.
    let mut parents: Vec<HttpRouteStatusParents> = previous_parents
        .iter()
        .filter(|entry| entry.controller_name != constants::KSBH_GATEWAY_CONTROLLER)
        .cloned()
        .collect();
    let mut ours = Vec::new();

    for (parent, outcome) in outcomes {
        let parent_ref = HttpRouteStatusParentsParentRef {
            group: parent.group.clone(),
            kind: parent.kind.clone(),
            name: parent.name.clone(),
            namespace: parent.namespace.clone(),
            port: parent.port,
            section_name: parent.section_name.clone(),
        };
        let previous = previous_parents
            .iter()
            .find(|entry| {
                entry.controller_name == constants::KSBH_GATEWAY_CONTROLLER
                    && entry.parent_ref == parent_ref
            })
            .map(|entry| entry.conditions.as_slice())
            .unwrap_or_default();

        let accepted = match (&outcome, &rejected) {
            (Ok(()), None) => {
                status::condition("Accepted", true, "Accepted", "", generation, previous)
            }
            (Ok(()), Some(message)) => status::condition(
                "Accepted",
                false,
                "UnsupportedValue",
                message,
                generation,
                previous,
            ),
            (Err(refusal), _) => status::condition(
                "Accepted",
                false,
                refusal.reason(),
                "the route attaches to no listener of this Gateway",
                generation,
                previous,
            ),
        };
        let mut conditions = vec![
            accepted,
            status::condition(
                "ResolvedRefs",
                resolved.0,
                resolved.1,
                &resolved.2,
                generation,
                previous,
            ),
        ];

        conditions.extend(exclusions::condition(route, &modules, generation, previous));

        if !skipped.is_empty() {
            conditions.push(status::condition(
                "PartiallyInvalid",
                true,
                "UnsupportedValue",
                &skipped.join("; "),
                generation,
                previous,
            ));
        }

        ours.push(HttpRouteStatusParents {
            conditions,
            controller_name: constants::KSBH_GATEWAY_CONTROLLER.to_string(),
            parent_ref,
        });
    }

    let previous_ours: Vec<&HttpRouteStatusParents> = previous_parents
        .iter()
        .filter(|entry| entry.controller_name == constants::KSBH_GATEWAY_CONTROLLER)
        .collect();

    // Writing an unchanged status would wake this reconcile again for nothing.
    if previous_ours != ours.iter().collect::<Vec<_>>() {
        parents.extend(ours);
        // Pinned to the version read, so a status another controller wrote since
        // is never overwritten: the write fails and is read again.
        let patch = serde_json::json!({
            "metadata": { "resourceVersion": route.metadata.resource_version },
            "status": { "parents": parents },
        });
        let route_api: Api<K> = Api::namespaced(ctx.client.clone(), &namespace);
        match route_api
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
