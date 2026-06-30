#[cfg(test)]
mod tests {
    #[test]
    fn runtime_snapshot_tracks_modules_and_ingresses() {
        let (reader, writer) = crate::routing::Router::create();

        let mut module_config = ksbh_types::KsbhHashMap::new();
        module_config.insert(
            ksbh_types::KsbhStr::from("content"),
            ksbh_types::KsbhStr::from("hello"),
        );

        writer.upsert_module(
            "robots-test",
            false,
            crate::KsbhArc::new(module_config),
            crate::modules::ModuleConfigurationSpec {
                name: "robots-test".to_string(),
                r#type: "robots-dot-txt".to_string(),
                weight: 100,
                global: false,
                secret_ref: None,
                config: None,
                requires_body: false,
                namespace_selector: None,
            },
        );

        let mut host_paths = crate::routing::HostPaths::default();
        host_paths.prefix.push((
            ksbh_types::KsbhStr::from("/"),
            crate::routing::RoutingDestination::Static,
        ));

        writer.insert_ingress(
            "ingress-a",
            "test",
            vec![(
                crate::KsbhArc::from(::std::sync::Arc::from("example.local")),
                host_paths,
            )]
            .into(),
            crate::routing::IngressModuleConfig {
                modules: vec![crate::KsbhArc::from(::std::sync::Arc::from("robots-test"))].into(),
                excluded_modules: vec![].into(),
            },
            None,
        );

        let snapshot = reader.snapshot_runtime_state();

        assert_eq!(snapshot.modules.len(), 1);
        assert_eq!(snapshot.modules[0].name, "robots-test");
        assert_eq!(snapshot.ingresses.len(), 1);
        assert_eq!(snapshot.ingresses[0].ingress_name, "ingress-a");
        assert_eq!(snapshot.ingresses[0].host, "example.local");
        assert_eq!(
            snapshot.ingresses[0].attached_modules,
            vec![ksbh_types::KsbhHeapStr::from("robots-test")].into()
        );
        assert_eq!(
            snapshot.ingresses[0].merged_modules,
            vec![ksbh_types::KsbhHeapStr::from("robots-test")].into()
        );
    }

    #[test]
    fn merged_modules_keep_global_and_ingress_scopes_separate() {
        let (reader, writer) = crate::routing::Router::create();

        writer.upsert_module(
            "global-low",
            true,
            crate::KsbhArc::new(ksbh_types::KsbhHashMap::new()),
            crate::modules::ModuleConfigurationSpec {
                name: "global-low".to_string(),
                r#type: "global-low".to_string(),
                weight: 10,
                global: true,
                secret_ref: None,
                config: None,
                requires_body: false,
                namespace_selector: None,
            },
        );
        writer.upsert_module(
            "global-high",
            true,
            crate::KsbhArc::new(ksbh_types::KsbhHashMap::new()),
            crate::modules::ModuleConfigurationSpec {
                name: "global-high".to_string(),
                r#type: "global-high".to_string(),
                weight: 100,
                global: true,
                secret_ref: None,
                config: None,
                requires_body: false,
                namespace_selector: None,
            },
        );
        writer.upsert_module(
            "ingress-high",
            false,
            crate::KsbhArc::new(ksbh_types::KsbhHashMap::new()),
            crate::modules::ModuleConfigurationSpec {
                name: "ingress-high".to_string(),
                r#type: "ingress-high".to_string(),
                weight: 1000,
                global: false,
                secret_ref: None,
                config: None,
                requires_body: false,
                namespace_selector: None,
            },
        );
        writer.upsert_module(
            "ingress-low",
            false,
            crate::KsbhArc::new(ksbh_types::KsbhHashMap::new()),
            crate::modules::ModuleConfigurationSpec {
                name: "ingress-low".to_string(),
                r#type: "ingress-low".to_string(),
                weight: 1,
                global: false,
                secret_ref: None,
                config: None,
                requires_body: false,
                namespace_selector: None,
            },
        );

        let mut host_paths = crate::routing::HostPaths::default();
        host_paths.prefix.push((
            ksbh_types::KsbhStr::from("/"),
            crate::routing::RoutingDestination::Static,
        ));

        writer.insert_ingress(
            "ingress-a",
            "test",
            vec![(
                crate::KsbhArc::from(::std::sync::Arc::from("example.local")),
                host_paths,
            )]
            .into(),
            crate::routing::IngressModuleConfig {
                modules: vec![
                    crate::KsbhArc::from(::std::sync::Arc::from("ingress-low")),
                    crate::KsbhArc::from(::std::sync::Arc::from("ingress-high")),
                ]
                .into(),
                excluded_modules: vec![].into(),
            },
            None,
        );

        let http_request =
            ksbh_types::prelude::HttpRequest::t_create("example.local", Some(b"/"), None);
        let route_match = reader
            .find_route(&http_request)
            .expect("expected Some(RequestMatch)");
        let module_names: Vec<_> = route_match
            .modules
            .iter()
            .map(|module| module.name.to_string())
            .collect();

        assert_eq!(
            module_names,
            vec!["global-high", "global-low", "ingress-high", "ingress-low"]
        );
    }

    #[test]
    fn reinsert_ingress_replaces_module_config_and_paths() {
        let (reader, writer) = crate::routing::Router::create();

        writer.upsert_module(
            "first",
            false,
            crate::KsbhArc::new(ksbh_types::KsbhHashMap::new()),
            crate::modules::ModuleConfigurationSpec {
                name: "first".to_string(),
                r#type: "first".to_string(),
                weight: 100,
                global: false,
                secret_ref: None,
                config: None,
                requires_body: false,
                namespace_selector: None,
            },
        );
        writer.upsert_module(
            "second",
            false,
            crate::KsbhArc::new(ksbh_types::KsbhHashMap::new()),
            crate::modules::ModuleConfigurationSpec {
                name: "second".to_string(),
                r#type: "second".to_string(),
                weight: 100,
                global: false,
                secret_ref: None,
                config: None,
                requires_body: false,
                namespace_selector: None,
            },
        );

        // First insert: ingress "ingress-a" attaches `first`.
        let mut first_paths = crate::routing::HostPaths::default();
        first_paths.prefix.push((
            ksbh_types::KsbhStr::from("/"),
            crate::routing::RoutingDestination::Static,
        ));
        writer.insert_ingress(
            "ingress-a",
            "test",
            vec![(
                crate::KsbhArc::from(::std::sync::Arc::from("example.local")),
                first_paths,
            )]
            .into(),
            crate::routing::IngressModuleConfig {
                modules: vec![crate::KsbhArc::from(::std::sync::Arc::from("first"))].into(),
                excluded_modules: vec![].into(),
            },
            None,
        );

        // Second insert of the same ingress: attach `second` instead.
        // Without idempotency, both `first` and `second` would be on the
        // host and `first` (older) would win the first-match in
        // find_route, leaving the stale module configuration active.
        let mut second_paths = crate::routing::HostPaths::default();
        second_paths.prefix.push((
            ksbh_types::KsbhStr::from("/"),
            crate::routing::RoutingDestination::Static,
        ));
        writer.insert_ingress(
            "ingress-a",
            "test",
            vec![(
                crate::KsbhArc::from(::std::sync::Arc::from("example.local")),
                second_paths,
            )]
            .into(),
            crate::routing::IngressModuleConfig {
                modules: vec![crate::KsbhArc::from(::std::sync::Arc::from("second"))].into(),
                excluded_modules: vec![].into(),
            },
            None,
        );

        let http_request =
            ksbh_types::prelude::HttpRequest::t_create("example.local", Some(b"/"), None);
        let route_match = reader
            .find_route(&http_request)
            .expect("expected Some(RequestMatch) after second insert");
        let module_names: Vec<_> = route_match
            .modules
            .iter()
            .map(|module| module.name.to_string())
            .collect();

        assert_eq!(
            module_names,
            vec!["second"],
            "re-inserting the same ingress must replace the previous \
             module configuration; the stale `first` module should not \
             still be attached to the host"
        );
    }

    #[test]
    fn equal_weights_are_tiebroken_by_name() {
        let (reader, writer) = crate::routing::Router::create();

        writer.upsert_module(
            "beta",
            true,
            crate::KsbhArc::new(ksbh_types::KsbhHashMap::new()),
            crate::modules::ModuleConfigurationSpec {
                name: "beta".to_string(),
                r#type: "beta".to_string(),
                weight: 5,
                global: true,
                secret_ref: None,
                config: None,
                requires_body: false,
                namespace_selector: None,
            },
        );
        writer.upsert_module(
            "alpha",
            true,
            crate::KsbhArc::new(ksbh_types::KsbhHashMap::new()),
            crate::modules::ModuleConfigurationSpec {
                name: "alpha".to_string(),
                r#type: "alpha".to_string(),
                weight: 5,
                global: true,
                secret_ref: None,
                config: None,
                requires_body: false,
                namespace_selector: None,
            },
        );

        let modules = reader.get_global_modules_configs();
        let module_names: Vec<_> = modules
            .iter()
            .map(|module| module.name.to_string())
            .collect();

        assert_eq!(module_names, vec!["alpha", "beta"]);
    }

    fn insert_host_with_path(
        writer: &crate::KsbhArc<dyn crate::traits::RouterWrite>,
        host: &str,
    ) {
        let mut host_paths = crate::routing::HostPaths::default();
        host_paths.prefix.push((
            ksbh_types::KsbhStr::from("/"),
            crate::routing::RoutingDestination::Static,
        ));
        writer.insert_ingress(
            "ingress-a",
            "test",
            vec![(crate::KsbhArc::from(::std::sync::Arc::from(host)), host_paths)]
                .into(),
            crate::routing::IngressModuleConfig {
                modules: vec![].into(),
                excluded_modules: vec![].into(),
            },
            None,
        );
    }

    fn ksbh_labels(
        pairs: &[(&str, &str)],
    ) -> ksbh_types::KsbhHashMap<ksbh_types::KsbhStr, ksbh_types::KsbhStr> {
        let mut m = ksbh_types::KsbhHashMap::new();
        for (k, v) in pairs {
            m.insert(
                ksbh_types::KsbhStr::from(*k),
                ksbh_types::KsbhStr::from(*v),
            );
        }
        m
    }

    fn module_names(
        route_match: &crate::routing::RequestMatch,
    ) -> Vec<String> {
        route_match
            .modules
            .iter()
            .map(|module| module.name.to_string())
            .collect()
    }

    #[test]
    fn selector_match_includes_module() {
        use k8s_openapi::apimachinery::pkg::apis::meta::v1::LabelSelector;
        use std::collections::BTreeMap;

        let (reader, writer) = crate::routing::Router::create();

        writer.update_ksbh_namespace_labels(ksbh_labels(&[("tier", "edge")]));

        let mut match_labels = BTreeMap::new();
        match_labels.insert("tier".to_string(), "edge".to_string());
        let selector = LabelSelector {
            match_labels: Some(match_labels),
            match_expressions: None,
        };

        writer.upsert_module(
            "edge-only",
            true,
            crate::KsbhArc::new(ksbh_types::KsbhHashMap::new()),
            crate::modules::ModuleConfigurationSpec {
                name: "edge-only".to_string(),
                r#type: "edge-only".to_string(),
                weight: 50,
                global: true,
                secret_ref: None,
                config: None,
                requires_body: false,
                namespace_selector: Some(selector),
            },
        );

        insert_host_with_path(&writer, "example.local");

        let http_request =
            ksbh_types::prelude::HttpRequest::t_create("example.local", Some(b"/"), None);
        let route_match = reader.find_route(&http_request).expect("Some(RequestMatch)");
        let names = module_names(&route_match);
        assert!(
            names.contains(&"edge-only".to_string()),
            "expected edge-only to be applied when ksbh labels match the selector, got {names:?}"
        );
    }

    #[test]
    fn selector_mismatch_excludes_module() {
        use k8s_openapi::apimachinery::pkg::apis::meta::v1::LabelSelector;
        use std::collections::BTreeMap;

        let (reader, writer) = crate::routing::Router::create();

        writer.update_ksbh_namespace_labels(ksbh_labels(&[("tier", "core")]));

        let mut match_labels = BTreeMap::new();
        match_labels.insert("tier".to_string(), "edge".to_string());
        let selector = LabelSelector {
            match_labels: Some(match_labels),
            match_expressions: None,
        };

        writer.upsert_module(
            "edge-only",
            true,
            crate::KsbhArc::new(ksbh_types::KsbhHashMap::new()),
            crate::modules::ModuleConfigurationSpec {
                name: "edge-only".to_string(),
                r#type: "edge-only".to_string(),
                weight: 50,
                global: true,
                secret_ref: None,
                config: None,
                requires_body: false,
                namespace_selector: Some(selector),
            },
        );

        insert_host_with_path(&writer, "example.local");

        let http_request =
            ksbh_types::prelude::HttpRequest::t_create("example.local", Some(b"/"), None);
        let route_match = reader.find_route(&http_request).expect("Some(RequestMatch)");
        let names = module_names(&route_match);
        assert!(
            !names.contains(&"edge-only".to_string()),
            "expected edge-only to be excluded when ksbh labels do not match the selector, got {names:?}"
        );
    }

    #[test]
    fn no_selector_always_included() {
        let (reader, writer) = crate::routing::Router::create();

        // Non-matching labels; a module with a selector would be excluded.
        writer.update_ksbh_namespace_labels(ksbh_labels(&[("tier", "core")]));

        writer.upsert_module(
            "anywhere",
            true,
            crate::KsbhArc::new(ksbh_types::KsbhHashMap::new()),
            crate::modules::ModuleConfigurationSpec {
                name: "anywhere".to_string(),
                r#type: "anywhere".to_string(),
                weight: 50,
                global: true,
                secret_ref: None,
                config: None,
                requires_body: false,
                namespace_selector: None,
            },
        );

        insert_host_with_path(&writer, "example.local");

        let http_request =
            ksbh_types::prelude::HttpRequest::t_create("example.local", Some(b"/"), None);
        let route_match = reader.find_route(&http_request).expect("Some(RequestMatch)");
        let names = module_names(&route_match);
        assert!(
            names.contains(&"anywhere".to_string()),
            "module with namespace_selector: None must be applied regardless of ksbh labels, got {names:?}"
        );
    }

    #[test]
    fn empty_labels_with_selector_excludes() {
        use k8s_openapi::apimachinery::pkg::apis::meta::v1::LabelSelector;
        use std::collections::BTreeMap;

        let (reader, writer) = crate::routing::Router::create();

        // ksbh_namespace_labels is the default (empty).

        let mut match_labels = BTreeMap::new();
        match_labels.insert("tier".to_string(), "edge".to_string());
        let selector = LabelSelector {
            match_labels: Some(match_labels),
            match_expressions: None,
        };

        writer.upsert_module(
            "edge-only",
            true,
            crate::KsbhArc::new(ksbh_types::KsbhHashMap::new()),
            crate::modules::ModuleConfigurationSpec {
                name: "edge-only".to_string(),
                r#type: "edge-only".to_string(),
                weight: 50,
                global: true,
                secret_ref: None,
                config: None,
                requires_body: false,
                namespace_selector: Some(selector),
            },
        );

        insert_host_with_path(&writer, "example.local");

        let http_request =
            ksbh_types::prelude::HttpRequest::t_create("example.local", Some(b"/"), None);
        let route_match = reader.find_route(&http_request).expect("Some(RequestMatch)");
        let names = module_names(&route_match);
        assert!(
            !names.contains(&"edge-only".to_string()),
            "module with a selector must be excluded when ksbh has no labels, got {names:?}"
        );
    }

    #[test]
    fn update_replaces_not_merges() {
        use k8s_openapi::apimachinery::pkg::apis::meta::v1::LabelSelector;
        use std::collections::BTreeMap;

        let (reader, writer) = crate::routing::Router::create();

        let mut match_labels = BTreeMap::new();
        match_labels.insert("a".to_string(), "1".to_string());
        let selector = LabelSelector {
            match_labels: Some(match_labels),
            match_expressions: None,
        };

        writer.upsert_module(
            "needs-a",
            true,
            crate::KsbhArc::new(ksbh_types::KsbhHashMap::new()),
            crate::modules::ModuleConfigurationSpec {
                name: "needs-a".to_string(),
                r#type: "needs-a".to_string(),
                weight: 50,
                global: true,
                secret_ref: None,
                config: None,
                requires_body: false,
                namespace_selector: Some(selector),
            },
        );

        insert_host_with_path(&writer, "example.local");
        let http_request =
            ksbh_types::prelude::HttpRequest::t_create("example.local", Some(b"/"), None);

        // First, set labels to {a:1} → needs-a matches.
        writer.update_ksbh_namespace_labels(ksbh_labels(&[("a", "1")]));
        let names_first = module_names(
            &reader
                .find_route(&http_request)
                .expect("Some(RequestMatch)"),
        );
        assert!(
            names_first.contains(&"needs-a".to_string()),
            "expected needs-a to apply when labels are {{a:1}}, got {names_first:?}"
        );

        // Then update labels to {b:2}. If the implementation merges instead
        // of replacing, "a=1" would still be present and needs-a would
        // still match. With proper replace, "a=1" is gone and needs-a
        // is excluded.
        writer.update_ksbh_namespace_labels(ksbh_labels(&[("b", "2")]));
        let names_second = module_names(
            &reader
                .find_route(&http_request)
                .expect("Some(RequestMatch)"),
        );
        assert!(
            !names_second.contains(&"needs-a".to_string()),
            "expected needs-a to be excluded after labels update replaces {{a:1}} with {{b:2}}, got {names_second:?}"
        );
    }

    #[test]
    fn update_triggers_reload_ingresses() {
        use k8s_openapi::apimachinery::pkg::apis::meta::v1::LabelSelector;
        use std::collections::BTreeMap;

        let (reader, writer) = crate::routing::Router::create();

        let mut match_labels = BTreeMap::new();
        match_labels.insert("tier".to_string(), "edge".to_string());
        let selector = LabelSelector {
            match_labels: Some(match_labels),
            match_expressions: None,
        };

        writer.upsert_module(
            "edge-only",
            true,
            crate::KsbhArc::new(ksbh_types::KsbhHashMap::new()),
            crate::modules::ModuleConfigurationSpec {
                name: "edge-only".to_string(),
                r#type: "edge-only".to_string(),
                weight: 50,
                global: true,
                secret_ref: None,
                config: None,
                requires_body: false,
                namespace_selector: Some(selector),
            },
        );

        insert_host_with_path(&writer, "example.local");
        let http_request =
            ksbh_types::prelude::HttpRequest::t_create("example.local", Some(b"/"), None);

        // First: labels {tier: edge} → edge-only applies.
        writer.update_ksbh_namespace_labels(ksbh_labels(&[("tier", "edge")]));
        let names_first = module_names(
            &reader
                .find_route(&http_request)
                .expect("Some(RequestMatch)"),
        );
        assert!(
            names_first.contains(&"edge-only".to_string()),
            "expected edge-only to apply when labels match, got {names_first:?}"
        );

        // Second: labels {tier: core} → edge-only no longer applies.
        // This requires reload_ingresses to have been called by
        // update_ksbh_namespace_labels; otherwise the host's merged
        // modules would be stale and edge-only would still appear.
        writer.update_ksbh_namespace_labels(ksbh_labels(&[("tier", "core")]));
        let names_second = module_names(
            &reader
                .find_route(&http_request)
                .expect("Some(RequestMatch)"),
        );
        assert!(
            !names_second.contains(&"edge-only".to_string()),
            "expected edge-only to be excluded after label change (regression: update_ksbh_namespace_labels must call reload_ingresses), got {names_second:?}"
        );
    }
}
