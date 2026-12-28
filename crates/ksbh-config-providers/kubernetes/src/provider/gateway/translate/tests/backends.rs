use k8s_openapi::{
    api::{
        core::v1::{ServicePort, ServiceSpec},
        networking::v1::ServiceBackendPort,
    },
    apimachinery::pkg::util::intstr::IntOrString,
};
use ksbh_core::routing::ServiceEndpoint;

use super::*;

/// The hosts of the Services a target routes to, with their weights.
fn endpoints(target: &RouteTargetDefinition) -> Vec<(Option<String>, u32)> {
    let host = |service: &ServiceDefinition| {
        service
            .endpoint
            .as_ref()
            .map(|endpoint| endpoint.host.clone())
    };

    match target {
        RouteTargetDefinition::Service(service) => vec![(host(service), 1)],
        RouteTargetDefinition::Weighted(services) => services
            .iter()
            .map(|(service, weight)| (host(service), *weight))
            .collect(),
        RouteTargetDefinition::Static { .. } => Vec::new(),
    }
}

#[test]
fn the_first_rule_wins_a_duplicate_path() {
    let rule = |service: &str| HttpRouteRules {
        backend_refs: Some(vec![backend(service)]),
        matches: Some(vec![path("/", HttpRouteRulesMatchesPathType::PathPrefix)]),
        ..Default::default()
    };
    let route = http_route(vec![rule("first"), rule("second")]);
    let services = ["first", "second"].map(|name| {
        let service = Service {
            spec: Some(ServiceSpec {
                cluster_ip: Some("10.0.0.1".to_string()),
                ports: Some(vec![ServicePort {
                    port: 80,
                    ..Default::default()
                }]),
                ..Default::default()
            }),
            ..Default::default()
        };
        (name.to_string(), service)
    });
    let (built, _) = routes(
        &route,
        "apps",
        &[(exact("a.example.com"), RouteScheme::Any)],
        &BTreeMap::from([("apps".to_string(), BTreeMap::from(services))]),
        &BTreeMap::new(),
    );
    let found: Vec<_> = built.iter().map(|route| endpoints(&route.target)).collect();

    assert_eq!(found, vec![vec![(Some("first.apps.svc".to_string()), 1)]]);
}

#[test]
fn a_service_in_another_namespace_is_used_only_when_it_was_allowed() {
    let rule = |prefix: &str, namespace: &str| HttpRouteRules {
        backend_refs: Some(vec![HttpRouteRulesBackendRefs {
            namespace: Some(namespace.to_string()),
            ..backend("web")
        }]),
        matches: Some(vec![path(
            prefix,
            HttpRouteRulesMatchesPathType::PathPrefix,
        )]),
        ..Default::default()
    };
    let route = http_route(vec![rule("/granted", "shared"), rule("/refused", "other")]);
    let service = Service {
        spec: Some(ServiceSpec {
            cluster_ip: Some("10.0.0.1".to_string()),
            ports: Some(vec![ServicePort {
                port: 80,
                ..Default::default()
            }]),
            ..Default::default()
        }),
        ..Default::default()
    };
    // Only the allowed Service is passed in, as the reconcile does.
    let services = BTreeMap::from([(
        "shared".to_string(),
        BTreeMap::from([("web".to_string(), service)]),
    )]);
    let (built, _) = routes(
        &route,
        "apps",
        &[(exact("a.example.com"), RouteScheme::Any)],
        &services,
        &BTreeMap::new(),
    );
    let found: Vec<_> = built.iter().map(|route| endpoints(&route.target)).collect();

    assert_eq!(
        found,
        vec![
            vec![(Some("web.shared.svc".to_string()), 1)],
            vec![(None, 1)]
        ]
    );
}

#[test]
fn several_backends_share_the_requests_by_weight() {
    let weighted = |name: &str, weight: Option<i32>| HttpRouteRulesBackendRefs {
        weight,
        ..backend(name)
    };
    let route = http_route(vec![
        HttpRouteRules {
            backend_refs: Some(vec![weighted("stable", Some(90)), weighted("canary", None)]),
            ..Default::default()
        },
        HttpRouteRules {
            backend_refs: Some(vec![weighted("off", Some(0))]),
            matches: Some(vec![path(
                "/off",
                HttpRouteRulesMatchesPathType::PathPrefix,
            )]),
            ..Default::default()
        },
    ]);

    let (built, skipped) = routes(
        &route,
        "apps",
        &[(exact("a.example.com"), RouteScheme::Any)],
        &BTreeMap::new(),
        &BTreeMap::new(),
    );
    let found: Vec<_> = built.iter().map(|route| endpoints(&route.target)).collect();

    assert!(skipped.is_empty(), "{skipped:?}");
    assert_eq!(
        found,
        vec![vec![(None, 90), (None, 1)], vec![(None, 0)]],
        "missing Services stay in the split and answer 500 for their share"
    );
    let invalid = built.iter().all(|route| {
        matches!(&route.target, RouteTargetDefinition::Weighted(services)
            if services.iter().all(|(service, _)| service.invalid))
    });
    assert!(invalid, "missing Services are invalid references");
}

#[test]
fn a_headless_service_is_reached_by_name_on_its_target_port() {
    let service = Service {
        spec: Some(ServiceSpec {
            cluster_ip: Some("None".to_string()),
            ports: Some(vec![ServicePort {
                port: 8080,
                target_port: Some(IntOrString::Int(3000)),
                ..Default::default()
            }]),
            ..Default::default()
        }),
        ..Default::default()
    };
    let port = ServiceBackendPort {
        name: None,
        number: Some(8080),
    };
    let target = shared::service_target(
        &BTreeMap::from([("web".to_string(), service)]),
        "apps",
        "web",
        Some(&port),
        None,
    );

    assert_eq!(
        target.endpoint,
        Some(ServiceEndpoint {
            host: "web.apps.svc".to_string(),
            port: 3000
        })
    );
}
