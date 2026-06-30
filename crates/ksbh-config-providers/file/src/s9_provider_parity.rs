//! Provider parity: file provider round-trip.
//!
//! Asserts that a YAML file config, when loaded by the file provider and
//! run through `IngressRecipe::emit`, produces a router snapshot that
//! routes a known request to the configured backend.
//!
//! This is the unit-test half of S9 ("provider parity"). The k8s
//! provider round-trip is deferred — it requires driving the
//! `IngressController` (an async kube informer) with a static fixture,
//! which is more involved. The seam between providers is the
//! `IngressData` struct in `ksbh_core::routing::ingress_recipe`; a
//! future test can build two `IngressData` values (one from a YAML
//! file, one from a hand-crafted k8s `Ingress` object) and assert
//! they produce identical router snapshots.

#![cfg(test)]

mod s9_provider_parity {
    use ksbh_core::config_provider::ConfigProvider;
    use ksbh_types::prelude::HttpRequest;

    const FIXTURE_YAML: &str = "
modules:
  - name: 'parity-robots'
    type: robotsdottxt
    global: true
    weight: 200
    requires_body: false
ingresses:
  - name: 'parity-app'
    host: 'parity.test.local'
    paths:
      - path: '/api'
        type: 'prefix'
        backend: 'service'
        service:
          name: '10.0.0.42'
          port: 8080
      - path: '/'
        type: 'prefix'
        backend: 'static'
    excluded_modules: []
    modules: []
";

    #[tokio::test]
    async fn file_provider_round_trip_routes_request_to_configured_backend() {
        let ctx = crate::test_utils::Context::new(FIXTURE_YAML);

        let (_certs_reader, certs_writer) = ksbh_core::certs::CertsRegistry::create();
        let (router_reader, router_writer) = ksbh_core::routing::Router::create();

        let provider = crate::FileProvider::new(ctx.tmp_file.path().as_os_str().to_str().unwrap());

        let (shutdown_tx, shutdown_rx) = tokio::sync::watch::channel(false);
        let emit_handle = tokio::spawn(async move {
            provider
                .emit(router_writer, certs_writer, shutdown_rx)
                .await
        });

        // Allow the async emit task to register the ingress.
        tokio::time::sleep(::std::time::Duration::from_millis(500)).await;

        let api_request = HttpRequest::t_create("parity.test.local", Some(b"/api"), None);
        let api_route = router_reader
            .find_route(&api_request)
            .expect("expected Some(RequestMatch) for /api on parity.test.local");

        let api_destination = match &api_route.destination {
            ksbh_core::routing::RoutingDestination::Upstream(upstream) => upstream,
            other => panic!("expected /api to route to an Upstream, got {:?}", other),
        };
        assert_eq!(api_destination.name.as_ref(), "10.0.0.42");
        assert_eq!(api_destination.port, 8080);

        let root_request = HttpRequest::t_create("parity.test.local", Some(b"/"), None);
        let root_route = router_reader
            .find_route(&root_request)
            .expect("expected Some(RequestMatch) for / on parity.test.local");
        assert!(
            matches!(
                root_route.destination,
                ksbh_core::routing::RoutingDestination::Static
            ),
            "expected / to route to Static, got {:?}",
            root_route.destination
        );

        // The global robots module must be in the chain.
        let global_modules = router_reader.get_global_modules_configs();
        assert_eq!(global_modules.len(), 1);
        assert_eq!(global_modules[0].name.as_ref(), "parity-robots");

        // The /api route must include the global robots module in its chain.
        let module_names: Vec<&str> = api_route.modules.iter().map(|m| m.name.as_ref()).collect();
        assert!(
            module_names.contains(&"parity-robots"),
            "expected global robots module in /api chain, got {:?}",
            module_names
        );

        let _ = shutdown_tx.send(true);
        let _ = emit_handle.await;
    }
}
