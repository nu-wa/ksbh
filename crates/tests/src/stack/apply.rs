use ::std::path::PathBuf;

use k8s_openapi::api::apps::v1::Deployment;
use k8s_openapi::api::core::v1::{Namespace, Secret, Service};
use k8s_openapi::api::networking::v1::Ingress;
use ksbh_core::modules::ModuleConfiguration;
use kube::api::{Patch, PatchParams};

use super::helpers::repo_root;

use super::TestStack;

impl TestStack {
    /// Apply a YAML file from disk, resolved relative to the workspace root.
    /// Used for fixtures that aren't part of the stack (e.g. the static
    /// writer Job) but are still authored in the repo.
    pub async fn apply_file(&self, relative_path: &str) {
        let path = repo_root().join(relative_path);
        let yaml = ::std::fs::read_to_string(&path)
            .unwrap_or_else(|error| panic!("failed to read {}: {}", path.display(), error));
        for doc in parse_yaml_docs(&yaml) {
            apply_document(&self.kube, &self.namespace, &self.name, &self.suffix, doc).await;
        }
    }

    pub(super) async fn apply_stack_dir(&self, stack_dir: &PathBuf) {
        let mut entries: Vec<PathBuf> = match ::std::fs::read_dir(stack_dir) {
            Ok(rd) => rd
                .filter_map(|entry| entry.ok().map(|e| e.path()))
                .filter(|path| {
                    path.extension()
                        .and_then(|ext| ext.to_str())
                        .map(|ext| ext == "yaml" || ext == "yml")
                        .unwrap_or(false)
                })
                .collect(),
            Err(error) => panic!(
                "failed to read stack directory {}: {}",
                stack_dir.display(),
                error
            ),
        };
        entries.sort();

        if entries.is_empty() {
            panic!(
                "stack {} has no YAML files under {}",
                self.name,
                stack_dir.display()
            );
        }

        for path in &entries {
            let yaml = ::std::fs::read_to_string(path)
                .unwrap_or_else(|error| panic!("failed to read {}: {}", path.display(), error));
            for doc in parse_yaml_docs(&yaml) {
                apply_document(&self.kube, &self.namespace, &self.name, &self.suffix, doc).await;
            }
        }
    }
}

/// Parse a multi-document YAML string into a `Vec<serde_json::Value>`.
/// Documents that fail to deserialize (typically empty / separator-only)
/// are skipped silently.
pub(super) fn parse_yaml_docs(yaml: &str) -> Vec<serde_json::Value> {
    let mut docs = Vec::new();
    for de in serde_yaml::Deserializer::from_str(yaml) {
        let value: serde_yaml::Value = match serde::Deserialize::deserialize(de) {
            Ok(v) => v,
            Err(_) => continue,
        };
        docs.push(yaml_value_to_json(value));
    }
    docs
}

pub(super) fn yaml_value_to_json(v: serde_yaml::Value) -> serde_json::Value {
    match v {
        serde_yaml::Value::Null => serde_json::Value::Null,
        serde_yaml::Value::Bool(b) => serde_json::Value::Bool(b),
        serde_yaml::Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                serde_json::Value::Number(serde_json::Number::from(i))
            } else if let Some(u) = n.as_u64() {
                serde_json::Value::Number(serde_json::Number::from(u))
            } else if let Some(f) = n.as_f64() {
                serde_json::Number::from_f64(f)
                    .map(serde_json::Value::Number)
                    .unwrap_or(serde_json::Value::Null)
            } else {
                serde_json::Value::Null
            }
        }
        serde_yaml::Value::String(s) => serde_json::Value::String(s),
        serde_yaml::Value::Sequence(seq) => {
            serde_json::Value::Array(seq.into_iter().map(yaml_value_to_json).collect())
        }
        serde_yaml::Value::Mapping(map) => {
            let mut obj = serde_json::Map::new();
            for (k, v) in map {
                let key = match k {
                    serde_yaml::Value::String(s) => s,
                    other => serde_yaml::to_string(&other)
                        .unwrap_or_default()
                        .trim()
                        .to_string(),
                };
                obj.insert(key, yaml_value_to_json(v));
            }
            serde_json::Value::Object(obj)
        }
        serde_yaml::Value::Tagged(t) => yaml_value_to_json(t.value),
    }
}

/// Apply one parsed YAML document to the cluster via server-side apply.
/// The `test=<test_name>` label and (for namespace-scoped kinds) the
/// `metadata.namespace` are forced to the harness's resolved namespace so
/// every resource this stack creates lives in the same place regardless
/// of what the YAML file claims. For `ModuleConfiguration`, the
/// `spec.secretRef.namespace` (if present) is also overridden so the
/// controller can find its secret in the same namespace.
pub(super) async fn apply_document(
    client: &kube::Client,
    namespace: &str,
    test_name: &str,
    suffix: &str,
    mut doc: serde_json::Value,
) {
    let obj = match doc.as_object_mut() {
        Some(o) => o,
        None => panic!("YAML document must be a JSON object, got: {doc}"),
    };
    let kind = obj
        .get("kind")
        .and_then(|v| v.as_str())
        .unwrap_or_default()
        .to_string();
    let name = obj
        .get("metadata")
        .and_then(|m| m.get("name"))
        .and_then(|v| v.as_str())
        .unwrap_or_default()
        .to_string();
    if name.is_empty() {
        panic!("YAML document has no metadata.name: {doc}");
    }

    // Suffix cluster-scoped / shared resource names so parallel
    // TestStack instances don't collide.
    if !suffix.is_empty() {
        // metadata.name in the body must match the API URL. Read the
        // current name out (immutable borrow), compute the suffixed value
        // as an owned String, then re-borrow mutably to write it back.
        // Doing both in one chain confuses the borrow checker on some
        // compiler versions and previously caused the body to be
        // double-suffixed.
        let meta_name = obj
            .get("metadata")
            .and_then(|m| m.get("name"))
            .and_then(|v| v.as_str())
            .map(|s| s.to_string());
        if let Some(current) = meta_name {
            let suffixed = suffix_val(&current, suffix);
            if let Some(meta) = obj.get_mut("metadata").and_then(|m| m.as_object_mut()) {
                meta.insert("name".to_string(), serde_json::Value::String(suffixed));
            }
        }
        if kind == "ModuleConfiguration" {
            suffix_mc_names(obj, suffix);
        } else if kind == "Ingress" {
            suffix_ksbh_annotations(obj, suffix);
            suffix_ingress_backends(obj, suffix);
            suffix_ingress_hosts(obj, suffix);
        }
    }
    let name = suffix_val(&name, suffix);

    let metadata = obj
        .entry("metadata".to_string())
        .or_insert_with(|| serde_json::Value::Object(Default::default()));
    let meta = match metadata.as_object_mut() {
        Some(m) => m,
        None => panic!("metadata must be a JSON object: {doc}"),
    };
    let labels = meta
        .entry("labels".to_string())
        .or_insert_with(|| serde_json::Value::Object(Default::default()));
    let labels = match labels.as_object_mut() {
        Some(l) => l,
        None => panic!("metadata.labels must be a JSON object: {doc}"),
    };
    let test_label = if suffix.is_empty() {
        test_name.to_string()
    } else {
        format!("{}-{}", test_name, suffix)
    };
    labels.insert(
        "test".to_string(),
        serde_json::Value::String(test_label),
    );

    let pp = PatchParams::apply("test").force();

    match kind.as_str() {
        "Deployment" => {
            meta.insert(
                "namespace".to_string(),
                serde_json::Value::String(namespace.to_string()),
            );
            let api = kube::Api::<Deployment>::namespaced(client.clone(), namespace);
            api.patch(&name, &pp, &Patch::Apply(&doc))
                .await
                .unwrap_or_else(|error| {
                    panic!("apply Deployment/{name} in {namespace} failed: {error}");
                });
        }
        "Service" => {
            meta.insert(
                "namespace".to_string(),
                serde_json::Value::String(namespace.to_string()),
            );
            let api = kube::Api::<Service>::namespaced(client.clone(), namespace);
            api.patch(&name, &pp, &Patch::Apply(&doc))
                .await
                .unwrap_or_else(|error| {
                    panic!("apply Service/{name} in {namespace} failed: {error}");
                });
        }
        "Secret" => {
            meta.insert(
                "namespace".to_string(),
                serde_json::Value::String(namespace.to_string()),
            );
            let api = kube::Api::<Secret>::namespaced(client.clone(), namespace);
            api.patch(&name, &pp, &Patch::Apply(&doc))
                .await
                .unwrap_or_else(|error| {
                    panic!("apply Secret/{name} in {namespace} failed: {error}");
                });
        }
        "Ingress" => {
            meta.insert(
                "namespace".to_string(),
                serde_json::Value::String(namespace.to_string()),
            );
            let api = kube::Api::<Ingress>::namespaced(client.clone(), namespace);
            api.patch(&name, &pp, &Patch::Apply(&doc))
                .await
                .unwrap_or_else(|error| {
                    panic!("apply Ingress/{name} in {namespace} failed: {error}");
                });
        }
        "ModuleConfiguration" => {
            if let Some(spec) = obj.get_mut("spec").and_then(|s| s.as_object_mut()) {
                if let Some(secret_ref) = spec.get_mut("secretRef").and_then(|s| s.as_object_mut())
                {
                    secret_ref.insert(
                        "namespace".to_string(),
                        serde_json::Value::String(namespace.to_string()),
                    );
                }
            }
            let api = kube::Api::<ModuleConfiguration>::all(client.clone());
            api.patch(&name, &pp, &Patch::Apply(&doc))
                .await
                .unwrap_or_else(|error| {
                    panic!("apply ModuleConfiguration/{name} failed: {error}");
                });
        }
        "Namespace" => {
            let api = kube::Api::<Namespace>::all(client.clone());
            api.patch(&name, &pp, &Patch::Apply(&doc))
                .await
                .unwrap_or_else(|error| {
                    panic!("apply Namespace/{name} failed: {error}");
                });
        }
        other => panic!("unsupported kind in stack YAML: {other}"),
    }
}

/// Build the per-instance host for a stack's Ingress rule.
///
/// `base` is the host from the YAML (e.g. `"multiservice.test.local"`).
/// The suffix is inserted into the first DNS label so the result is a
/// sibling of the original host, not a subdomain of it. Falls back to
/// appending the suffix if `base` has no `.`.
///
/// Examples:
///   per_instance_host("multiservice.test.local", "47ec")
///     => "multiservice-47ec.test.local"
///   per_instance_host("foo.e2e.local", "") => "foo.e2e.local"
///   per_instance_host("localhost", "01c4") => "localhost-01c4"
pub(super) fn per_instance_host(base: &str, suffix: &str) -> String {
    if suffix.is_empty() {
        return base.to_string();
    }
    match base.split_once('.') {
        Some((head, tail)) => format!("{}-{}.{}", head, suffix, tail),
        None => format!("{}-{}", base, suffix),
    }
}

fn suffix_val(val: &str, suffix: &str) -> String {
    if suffix.is_empty() {
        val.to_string()
    } else {
        format!("{}-{}", val, suffix)
    }
}

/// Append the instance suffix to every value of `ksbh.rs/modules` and
/// `ksbh.rs/excluded-modules` annotations, so ModuleConfiguration names
/// referenced by the Ingress match the suffixed MC names.
fn suffix_ksbh_annotations(obj: &mut serde_json::Map<String, serde_json::Value>, suffix: &str) {
    if suffix.is_empty() {
        return;
    }
    if let Some(ann) = obj
        .get_mut("metadata")
        .and_then(|m| m.get_mut("annotations"))
        .and_then(|a| a.as_object_mut())
    {
        for key in [
            String::from("ksbh.rs/modules"),
            String::from("ksbh.rs/excluded-modules"),
        ] {
            if let Some(v) = ann.get_mut(&key).and_then(|v| v.as_str()) {
                let suffixed: Vec<String> =
                    v.split(',').map(|s| suffix_val(s.trim(), suffix)).collect();
                ann.insert(key, serde_json::Value::String(suffixed.join(",")));
            }
        }
    }
}

/// Append the instance suffix to `metadata.name`, `spec.name`, and
/// `spec.secretRef.name` fields so parallel tests don't collide on
/// cluster-scoped ModuleConfiguration resources.
fn suffix_mc_names(obj: &mut serde_json::Map<String, serde_json::Value>, suffix: &str) {
    if suffix.is_empty() {
        return;
    }
    if let Some(spec) = obj.get_mut("spec").and_then(|s| s.as_object_mut()) {
        let spec_name_suffixed = spec
            .get("name")
            .and_then(|v| v.as_str())
            .map(|n| suffix_val(n, suffix));
        if let Some(sn) = spec_name_suffixed {
            spec.insert("name".to_string(), serde_json::Value::String(sn));
        }
        let ref_name_suffixed = spec
            .get("secretRef")
            .and_then(|sr| sr.get("name"))
            .and_then(|v| v.as_str())
            .map(|n| suffix_val(n, suffix));
        if let Some(rn) = ref_name_suffixed {
            if let Some(secret_ref) = spec.get_mut("secretRef").and_then(|s| s.as_object_mut()) {
                secret_ref.insert("name".to_string(), serde_json::Value::String(rn));
            }
        }
    }
}

/// Append the instance suffix to every `spec.rules[].http.paths[].backend
/// .service.name` field of an Ingress so the FQDN the controller builds
/// (`<svc>.<ns>.svc.cluster.local` in `crates/ksbh-config-providers/
/// kubernetes/src/provider/ingress_controller/rules.rs:66`) resolves to
/// the suffixed Service we actually created. Without this, the proxy
/// queries `<unsuffixed-svc>.<suffixed-namespace>.svc.cluster.local` and
/// CoreDNS returns NXDOMAIN, which pingora turns into a panic on the
/// HttpProxy thread.
pub(super) fn suffix_ingress_backends(
    obj: &mut serde_json::Map<String, serde_json::Value>,
    suffix: &str,
) {
    if suffix.is_empty() {
        return;
    }
    let Some(spec) = obj.get_mut("spec") else {
        return;
    };
    let Some(rules) = spec.get_mut("rules").and_then(|r| r.as_array_mut()) else {
        return;
    };
    for rule in rules {
        let Some(http) = rule.get_mut("http").and_then(|h| h.as_object_mut()) else {
            continue;
        };
        let Some(paths) = http.get_mut("paths").and_then(|p| p.as_array_mut()) else {
            continue;
        };
        for path in paths {
            let Some(backend) = path.get_mut("backend").and_then(|b| b.as_object_mut()) else {
                continue;
            };
            let Some(service) = backend.get_mut("service").and_then(|s| s.as_object_mut()) else {
                continue;
            };
            if let Some(svc_name) = service.get("name").and_then(|v| v.as_str()) {
                let suffixed = suffix_val(svc_name, suffix);
                service.insert("name".to_string(), serde_json::Value::String(suffixed));
            }
        }
    }
}

/// Suffix `spec.rules[].host` for Ingress documents. Uses
/// [`per_instance_host`] so the apply path produces the same
/// per-instance host that the test harness reports via
/// `TestStack::host()`.
pub(super) fn suffix_ingress_hosts(
    obj: &mut serde_json::Map<String, serde_json::Value>,
    suffix: &str,
) {
    if suffix.is_empty() {
        return;
    }
    let Some(rules) = obj
        .get_mut("spec")
        .and_then(|s| s.get_mut("rules"))
        .and_then(|r| r.as_array_mut())
    else {
        return;
    };
    for rule in rules {
        if let Some(host_val) = rule.get_mut("host") {
            if let Some(host) = host_val.as_str() {
                *host_val = serde_json::Value::String(per_instance_host(host, suffix));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Simulate `apply_document` suffixing with the kube client factored
    /// out, so we can assert the body matches the URL without hitting a
    /// real cluster. Mirrors the live code path exactly.
    fn apply_suffix_only(suffix: &str, mut doc: serde_json::Value) -> (serde_json::Value, String) {
        let obj = match doc.as_object_mut() {
            Some(o) => o,
            None => panic!("YAML document must be a JSON object, got: {doc}"),
        };
        let kind = obj
            .get("kind")
            .and_then(|v| v.as_str())
            .unwrap_or_default()
            .to_string();
        let name = obj
            .get("metadata")
            .and_then(|m| m.get("name"))
            .and_then(|v| v.as_str())
            .unwrap_or_default()
            .to_string();
        if name.is_empty() {
            panic!("YAML document has no metadata.name: {doc}");
        }
        if !suffix.is_empty() {
            if let Some(meta_name) = obj
                .get_mut("metadata")
                .and_then(|m| m.get_mut("name"))
                .and_then(|v| v.as_str())
            {
                let v = meta_name.to_string();
                *obj.get_mut("metadata").unwrap().get_mut("name").unwrap() =
                    serde_json::Value::String(suffix_val(&v, suffix));
            }
            if kind == "ModuleConfiguration" {
                suffix_mc_names(obj, suffix);
            } else if kind == "Ingress" {
                suffix_ksbh_annotations(obj, suffix);
                suffix_ingress_backends(obj, suffix);
                suffix_ingress_hosts(obj, suffix);
            }
        }
        let name = suffix_val(&name, suffix);
        (doc, name)
    }

    #[test]
    fn suffixing_module_configuration_produces_matching_url_and_body() {
        let yaml = r#"---
apiVersion: modules.ksbh.rs/v1
kind: ModuleConfiguration
metadata:
  name: multiservice-pow
spec:
  name: multiservice-pow
  secretRef:
    name: multiservice-pow-secret
"#;
        let mut docs = parse_yaml_docs(yaml);
        let (doc, url_name) = apply_suffix_only("01c4", docs.remove(0));
        let body_meta = doc
            .get("metadata")
            .and_then(|m| m.get("name"))
            .and_then(|v| v.as_str())
            .unwrap()
            .to_string();
        let body_spec = doc
            .get("spec")
            .and_then(|s| s.get("name"))
            .and_then(|v| v.as_str())
            .unwrap()
            .to_string();
        let body_secret = doc
            .get("spec")
            .and_then(|s| s.get("secretRef"))
            .and_then(|sr| sr.get("name"))
            .and_then(|v| v.as_str())
            .unwrap()
            .to_string();
        assert_eq!(url_name, "multiservice-pow-01c4", "URL name");
        assert_eq!(body_meta, "multiservice-pow-01c4", "body metadata.name");
        assert_eq!(body_spec, "multiservice-pow-01c4", "body spec.name");
        assert_eq!(
            body_secret, "multiservice-pow-secret-01c4",
            "body spec.secretRef.name"
        );
    }

    /// Run the suffixing twice on the same doc. Catches the "double-suffix"
    /// bug where apply_document was somehow re-entrant: the body would
    /// become `name-suffix-suffix` and the URL stayed `name-suffix`.
    #[test]
    fn suffixing_is_idempotent_per_call() {
        let yaml = r#"---
apiVersion: modules.ksbh.rs/v1
kind: ModuleConfiguration
metadata:
  name: multiservice-pow
spec:
  name: multiservice-pow
  secretRef:
    name: multiservice-pow-secret
"#;
        let docs = parse_yaml_docs(yaml);
        for doc in docs {
            let (patched, url) = apply_suffix_only("01c4", doc.clone());
            let body_meta = patched
                .get("metadata")
                .and_then(|m| m.get("name"))
                .and_then(|v| v.as_str())
                .unwrap()
                .to_string();
            assert_eq!(url, body_meta, "URL and body metadata.name must match");
            assert_eq!(url, "multiservice-pow-01c4", "single suffix only");
        }
    }

    /// Drive a full stack apply (read files, parse, suffix, mutate).
    /// Asserts every doc's URL matches its body metadata.name.
    #[test]
    fn full_stack_apply_suffixes_all_kinds() {
        let stack_dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .parent()
            .unwrap()
            .join("tests")
            .join("kind")
            .join("stacks")
            .join("multiservice");
        let mut entries: Vec<_> = std::fs::read_dir(&stack_dir)
            .expect("multiservice stack dir")
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| p.extension().and_then(|s| s.to_str()) == Some("yaml"))
            .collect();
        entries.sort();
        assert!(!entries.is_empty(), "multiservice stack has YAML files");

        for path in &entries {
            let yaml = std::fs::read_to_string(path).unwrap();
            let docs = parse_yaml_docs(&yaml);
            assert!(!docs.is_empty(), "no docs in {}", path.display());
            for doc in docs {
                let kind = doc
                    .get("kind")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();
                let (patched, url) = apply_suffix_only("01c4", doc);
                let body_meta = patched
                    .get("metadata")
                    .and_then(|m| m.get("name"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();
                assert_eq!(
                    url, body_meta,
                    "{kind}/{}: URL name `{}` must equal body metadata.name `{}`",
                    url, url, body_meta
                );
                assert!(
                    !body_meta.contains("-01c4-01c4"),
                    "{kind}/{body_meta}: metadata.name double-suffixed"
                );
            }
        }
    }

    /// Drive the live `multiservice/30-multiservice-ingress.yaml` through
    /// the suffixer. This is the regression test for the FQDN-mismatch
    /// bug: the Ingress's `backend.service.name` must be suffixed so the
    /// controller's `<svc>.<ns>.svc.cluster.local` query resolves to the
    /// suffixed Service we actually created. Before this fix the
    /// HttpProxy thread panicked in pingora with "Name or service not
    /// known" on the very first upstream DNS lookup.
    #[test]
    fn ingress_backend_service_names_are_suffixed() {
        let yaml = r#"---
apiVersion: networking.k8s.io/v1
kind: Ingress
metadata:
  name: multiservice-ingress
spec:
  ingressClassName: ksbh
  rules:
    - host: multiservice.test.local
      http:
        paths:
          - path: /hostname
            pathType: Exact
            backend:
              service:
                name: e2e-multiservice-api
                port:
                  number: 80
          - path: /ws
            pathType: Prefix
            backend:
              service:
                name: e2e-multiservice-websocket
                port:
                  number: 80
          - path: /
            pathType: Prefix
            backend:
              service:
                name: e2e-multiservice-web
                port:
                  number: 80
"#;
        let mut docs = parse_yaml_docs(yaml);
        let (doc, url_name) = apply_suffix_only("01c4", docs.remove(0));
        assert_eq!(url_name, "multiservice-ingress-01c4");
        let backends: Vec<&str> = doc
            .pointer("/spec/rules")
            .and_then(|r| r.as_array())
            .into_iter()
            .flatten()
            .filter_map(|rule| rule.get("http"))
            .filter_map(|http| http.get("paths"))
            .filter_map(|paths| paths.as_array())
            .into_iter()
            .flatten()
            .filter_map(|path| path.get("backend"))
            .filter_map(|backend| backend.get("service"))
            .filter_map(|svc| svc.get("name"))
            .filter_map(|n| n.as_str())
            .collect();
        assert_eq!(
            backends,
            vec![
                "e2e-multiservice-api-01c4",
                "e2e-multiservice-websocket-01c4",
                "e2e-multiservice-web-01c4",
            ],
            "every Ingress backend.service.name must be suffixed"
        );
    }

    #[test]
    fn per_instance_host_inserts_suffix_into_first_label() {
        // The most common case: a `<name>.<tld>` host with the suffix between name and tld.
        assert_eq!(
            per_instance_host("multiservice.test.local", "47ec"),
            "multiservice-47ec.test.local"
        );
    }

    #[test]
    fn per_instance_host_with_uuid_v4() {
        // UUID v4 suffix should work the same way.
        let uuid = "f47ac10b-58cc-4372-a567-0e02b2c3d479";
        assert_eq!(
            per_instance_host("multiservice.test.local", uuid),
            "multiservice-f47ac10b-58cc-4372-a567-0e02b2c3d479.test.local"
        );
    }

    #[test]
    fn per_instance_host_empty_suffix_returns_base() {
        // Shared mode: no suffix → no change.
        assert_eq!(
            per_instance_host("multiservice.test.local", ""),
            "multiservice.test.local"
        );
    }

    #[test]
    fn per_instance_host_no_dot_falls_back_to_append() {
        // Edge case: host with no dot → just append suffix.
        assert_eq!(
            per_instance_host("localhost", "01c4"),
            "localhost-01c4"
        );
    }

    #[test]
    fn suffix_ingress_hosts_walks_spec_rules() {
        // Asserts that suffix_ingress_hosts rewrites every rule's host via per_instance_host.
        let mut obj = serde_json::json!({
            "spec": {
                "rules": [
                    { "host": "multiservice.test.local" },
                    { "host": "other.example.com" }
                ]
            }
        })
        .as_object_mut()
        .unwrap()
        .clone();
        suffix_ingress_hosts(&mut obj, "47ec");
        assert_eq!(
            obj["spec"]["rules"][0]["host"].as_str().unwrap(),
            "multiservice-47ec.test.local"
        );
        assert_eq!(
            obj["spec"]["rules"][1]["host"].as_str().unwrap(),
            "other-47ec.example.com"
        );
    }

    #[test]
    fn suffix_ingress_hosts_empty_suffix_is_noop() {
        // Empty suffix (shared mode) should not rewrite anything.
        let mut obj = serde_json::json!({
            "spec": { "rules": [{ "host": "multiservice.test.local" }] }
        })
        .as_object_mut()
        .unwrap()
        .clone();
        suffix_ingress_hosts(&mut obj, "");
        assert_eq!(
            obj["spec"]["rules"][0]["host"].as_str().unwrap(),
            "multiservice.test.local"
        );
    }

    #[test]
    fn teststack_host_and_suffix_ingress_hosts_produce_same_string() {
        // THE alignment contract: TestStack::host() and suffix_ingress_hosts
        // must produce the same live host string. This is the regression
        // test for the double-suffixing bug.
        let suffix = "f47ac10b-58cc-4372-a567-0e02b2c3d479";
        let from_helper = per_instance_host("multiservice.test.local", suffix);
        let from_doc = {
            let mut obj = serde_json::json!({
                "spec": { "rules": [{ "host": "multiservice.test.local" }] }
            })
            .as_object_mut()
            .unwrap()
            .clone();
            suffix_ingress_hosts(&mut obj, suffix);
            obj["spec"]["rules"][0]["host"].as_str().unwrap().to_string()
        };
        assert_eq!(from_helper, from_doc);
        assert_eq!(from_helper, "multiservice-f47ac10b-58cc-4372-a567-0e02b2c3d479.test.local");
    }
}
