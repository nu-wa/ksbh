use super::*;

fn static_backend(name: &str) -> HttpRouteRulesBackendRefs {
    HttpRouteRulesBackendRefs {
        group: Some("ksbh.rs".to_string()),
        kind: Some("Static".to_string()),
        name: name.to_string(),
        ..Default::default()
    }
}

/// The target of the one route built for a rule with these backendRefs, and what was skipped.
fn build(backends: Vec<HttpRouteRulesBackendRefs>) -> (Vec<RouteTargetDefinition>, Vec<String>) {
    let route = http_route(vec![HttpRouteRules {
        backend_refs: Some(backends),
        ..Default::default()
    }]);
    let (built, skipped) = routes(
        &route,
        "apps",
        &[(exact("a.example.com"), RouteScheme::Any)],
        &BTreeMap::new(),
        &BTreeMap::new(),
    );

    (
        built.into_iter().map(|route| route.target).collect(),
        skipped,
    )
}

#[test]
fn the_static_backend_serves_the_static_files() {
    let (targets, skipped) = build(vec![static_backend("default")]);

    assert!(matches!(
        targets.as_slice(),
        [RouteTargetDefinition::Static {
            list_directory: None
        }]
    ));
    assert!(skipped.is_empty());
}

#[test]
fn a_port_and_a_weight_on_the_static_backend_change_nothing() {
    let backend = HttpRouteRulesBackendRefs {
        port: Some(80),
        weight: Some(0),
        ..static_backend("default")
    };

    assert!(matches!(
        build(vec![backend]).0.as_slice(),
        [RouteTargetDefinition::Static { .. }]
    ));
}

#[test]
fn another_name_answers_500() {
    let (targets, skipped) = build(vec![static_backend("other")]);

    assert!(matches!(
        targets.as_slice(),
        [RouteTargetDefinition::Service(service)] if service.invalid
    ));
    assert_eq!(skipped.len(), 1);
}

#[test]
fn the_static_backend_next_to_a_service_answers_500() {
    let (targets, skipped) = build(vec![static_backend("default"), backend("web")]);

    assert!(matches!(
        targets.as_slice(),
        [RouteTargetDefinition::Service(service)] if service.invalid
    ));
    assert_eq!(skipped.len(), 1);
}

#[test]
fn a_service_called_default_is_still_a_service() {
    let (targets, _) = build(vec![backend("default")]);

    assert!(matches!(
        targets.as_slice(),
        [RouteTargetDefinition::Service(_)]
    ));
}
