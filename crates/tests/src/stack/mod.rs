//! `TestStack` — k8s e2e harness.
//!
//! Owns a `kube::Client` and an `E2eConfig` (read from env at construction
//! time). Every k8s operation goes through this struct via the `kube`
//! Rust client, so test bodies never see kubectl strings.
//!
//! A `TestStack` is created with `TestStack::for_stack(name)`, which:
//!
//! 1. Resolves a per-instance namespace by appending a 4-character random
//!    hex suffix to the base namespace from `KSBH_E2E_NAMESPACE` (default
//!    `"ksbh"`). To opt out of the unique-namespace behaviour and share the
//!    base namespace across all stacks (e.g. for stacks that reference
//!    fixtures provisioned by the e2e bootstrap), set
//!    `KSBH_E2E_NAMESPACE_SHARED=1` or set `KSBH_E2E_NAMESPACE=ksbh-shared`.
//! 2. Creates that namespace on the cluster (idempotent on 409).
//! 3. Applies every YAML in `tests/kind/stacks/<name>/` (lex order) into
//!    the unique namespace via `kube::api::Patch::Apply` server-side apply.
//! 4. Waits for every `Deployment` it created to report
//!    `condition.type=Available, status=True` (120s timeout each), dumping
//!    the deployment's `status.conditions` on timeout.
//!
//! Teardown is explicit: call [`TestStack::teardown`] (typically from a
//! `finally` block). There is no async `Drop` — if a test fails midway, the
//! resources stay around and the next test run's teardown will sweep them.
//! This is intentional; it keeps leaked artifacts debuggable in the cluster
//! and avoids surprising the user with a runtime inside `Drop`.
//!
//! Required env (with defaults):
//! - `KSBH_E2E_HTTP_ADDR`            (default `http://127.0.0.1:18080`)
//! - `KSBH_E2E_HTTPS_ADDR`           (default `https://127.0.0.1:18443`)
//! - `KSBH_E2E_TRUSTED_HTTP_ADDR`    (default `http://127.0.0.1:19080`)
//! - `KSBH_E2E_TRUSTED_HTTPS_ADDR`   (default `https://127.0.0.1:19443`)
//! - `KSBH_E2E_PROFILING_ADDR`       (default `http://127.0.0.1:18083`)
//! - `KSBH_E2E_METRICS_ADDR`         (default `http://127.0.0.1:18084`)
//! - `KSBH_E2E_NAMESPACE`             (default `ksbh`)
//! - `KSBH_E2E_NAMESPACE_SHARED=1`    opt out of the unique-namespace behaviour

pub mod apply;
pub mod helpers;
pub mod teardown;
pub mod wait;

use k8s_openapi::api::core::v1::{Namespace, Secret};
use k8s_openapi::api::networking::v1::Ingress;
use k8s_openapi::apimachinery::pkg::apis::meta::v1::ObjectMeta;
use ksbh_core::modules::ModuleConfiguration;
use kube::api::{DeleteParams, ListParams, Patch, PatchParams, PostParams};
use tracing::warn;

use sha2::{Digest, Sha256};

use helpers::{env_or, resolve_namespace, stacks_dir};

/// Addresses of the ksbh listeners used by the e2e tests.
///
/// Duplicates the fields of `common::E2eConfig` because `stack.rs` lives in
/// `src/`, not in `tests/`, and the user asked us to keep `common` untouched
/// for now. If a second consumer appears, move this struct to a shared
/// `src/` module.
#[derive(Debug, Clone)]
pub struct E2eConfig {
    pub http_addr: String,
    pub https_addr: String,
    pub trusted_http_addr: String,
    pub trusted_https_addr: String,
    pub profiling_addr: String,
    pub metrics_addr: String,
    /// Base namespace from `KSBH_E2E_NAMESPACE`; unchanged by the
    /// unique-suffix logic. Useful when a fixture was provisioned under
    /// the base namespace (e.g. by the e2e bootstrap).
    pub namespace: String,
}

impl E2eConfig {
    fn from_env() -> Self {
        Self {
            http_addr: env_or("KSBH_E2E_HTTP_ADDR", "http://127.0.0.1:18080"),
            https_addr: env_or("KSBH_E2E_HTTPS_ADDR", "https://127.0.0.1:18443"),
            trusted_http_addr: env_or("KSBH_E2E_TRUSTED_HTTP_ADDR", "http://127.0.0.1:19080"),
            trusted_https_addr: env_or("KSBH_E2E_TRUSTED_HTTPS_ADDR", "https://127.0.0.1:19443"),
            profiling_addr: env_or("KSBH_E2E_PROFILING_ADDR", "http://127.0.0.1:18083"),
            metrics_addr: env_or("KSBH_E2E_METRICS_ADDR", "http://127.0.0.1:18084"),
            namespace: env_or("KSBH_E2E_NAMESPACE", "ksbh"),
        }
    }
}

/// Harness for a k8s e2e scenario built from a `tests/kind/stacks/<name>/`
/// directory. Apply-on-construct, explicit teardown. No `Drop`.
pub struct TestStack {
    name: String,
    /// The resolved (per-instance) namespace. In the default mode this
    /// is `<base>-<4-hex-suffix>`; in shared mode it equals the base.
    namespace: String,
    /// The hex suffix (empty string in shared mode). Appended to
    /// cluster-scoped resource names to avoid collisions.
    suffix: String,
    kube: kube::Client,
    cfg: E2eConfig,
    client: reqwest::Client,
}

impl TestStack {
    /// Build a harness, create the unique namespace, and apply every
    /// `*.yaml` under `tests/kind/stacks/<name>/` (lex order). Waits for
    /// every `Deployment` it created to become `Available`.
    pub async fn for_stack(name: &str) -> Self {
        let kube = kube::Client::try_default()
            .await
            .expect("failed to construct Kubernetes client for TestStack");
        let cfg = E2eConfig::from_env();

        let client = reqwest::Client::builder()
            .danger_accept_invalid_certs(true)
            .redirect(reqwest::redirect::Policy::none())
            .timeout(tokio::time::Duration::from_secs(5))
            .build()
            .expect("failed to build reqwest client for TestStack");

        let namespace = resolve_namespace(name, &cfg);
        let prefix = format!("{}-", cfg.namespace);
        let suffix = if namespace != cfg.namespace {
            namespace.strip_prefix(&prefix).unwrap_or("").to_string()
        } else {
            String::new()
        };
        let stack = Self {
            name: name.to_string(),
            namespace,
            suffix,
            kube,
            cfg,
            client,
        };

        stack.create_namespace().await;
        stack.apply_stack_dir(&stacks_dir().join(name)).await;
        stack.wait_for_deployments().await;
        stack
    }

    /// Append the unique namespace suffix to a cluster-scoped resource
    /// name so parallel TestStack instances don't collide.
    fn resource_name(&self, base: &str) -> String {
        if self.suffix.is_empty() {
            base.to_string()
        } else {
            format!("{}-{}", base, self.suffix)
        }
    }

    /// Return the per-instance host for this stack's multiservice ingress.
    /// `per_instance_host` (in `apply.rs`) is the single source of truth for
    /// where the suffix goes; the Ingress YAML is rewritten with the same
    /// helper, so these two values cannot drift.
    pub fn host(&self) -> String {
        apply::per_instance_host("multiservice.test.local", &self.suffix)
    }

    /// Return the live per-instance host for the given base host.
    /// Delegates to [`apply::per_instance_host`] so the result is guaranteed
    /// to match what `apply_document` writes into the Ingress YAML.
    pub fn host_for(&self, base: &str) -> String {
        apply::per_instance_host(base, &self.suffix)
    }

    /// Borrow the underlying kube client (read-only; only used for things
    /// the harness does not yet wrap, like reading pod logs on failure).
    pub fn kube(&self) -> &kube::Client {
        &self.kube
    }

    /// Borrow the parsed env config (http addr, base namespace, etc.).
    pub fn config(&self) -> &E2eConfig {
        &self.cfg
    }

    /// The reqwest client used by `wait_for_route*`. Tests rarely need this
    /// directly; reach for it only if a scenario needs to send a custom
    /// request that the wrappers don't cover.
    pub fn http(&self) -> &reqwest::Client {
        &self.client
    }

    /// Apply a JSON merge patch to a `ModuleConfiguration` named `name`.
    /// Returns when the patch is accepted by the apiserver. Example:
    /// ```ignore
    /// stack.patch_module("s1-pow", json!({"spec": {"weight": 50}})).await;
    /// ```
    pub async fn patch_module(&self, name: &str, patch: serde_json::Value) {
        let qualified = self.resource_name(name);
        let api = kube::Api::<ModuleConfiguration>::all(self.kube.clone());
        api.patch(&qualified, &PatchParams::default(), &Patch::Merge(&patch))
            .await
            .unwrap_or_else(|error| {
                panic!("patch ModuleConfiguration/{qualified} failed: {error}");
            });
    }

    /// Open a TLS connection to ksbh's HTTPS listener, SNI = `host`, and
    /// return the SHA-256 fingerprint of the served certificate. Used by
    /// S7 to assert cert rotation took effect. Polls every 500ms up to
    /// `timeout`; panics with the last error if the cert never matches
    /// `expected` (when `Some`).
    pub async fn served_cert_sha256(&self, host: &str, expected: Option<&str>) -> String {
        let https_addr = self
            .cfg
            .https_addr
            .trim_start_matches("https://")
            .trim_start_matches("http://")
            .to_string();
        let timeout = tokio::time::Duration::from_secs(30);
        let start = tokio::time::Instant::now();
        let mut last = String::new();

        use openssl::ssl::{SslConnector, SslMethod, SslVerifyMode};
        use std::net::TcpStream;

        let mut builder = SslConnector::builder(SslMethod::tls_client())
            .expect("SslConnector::builder failed");
        builder.set_verify(SslVerifyMode::NONE);
        let connector = builder.build();

        while start.elapsed() < timeout {
            let per_call_deadline = tokio::time::Duration::from_secs(5);
            let host_owned = host.to_string();
            let https_addr_owned = https_addr.clone();
            let connector_for_call = connector.clone();

            let result = tokio::time::timeout(
                per_call_deadline,
                tokio::task::spawn_blocking(move || -> Result<String, String> {
                    let tcp = TcpStream::connect(&https_addr_owned)
                        .map_err(|e| format!("tcp connect failed: {e}"))?;
                    let ssl = connector_for_call
                        .connect(&host_owned, tcp)
                        .map_err(|e| format!("tls handshake failed: {e}"))?;
                    let cert = ssl
                        .ssl()
                        .peer_certificate()
                        .ok_or_else(|| "no peer cert".to_string())?;
                    let der = cert
                        .to_der()
                        .map_err(|e| format!("x509 to_der failed: {e}"))?;
                    let mut hasher = Sha256::new();
                    hasher.update(&der);
                    Ok::<String, String>(hex::encode(hasher.finalize()))
                }),
            )
            .await;

            let fp_result: Result<String, String> = match result {
                Ok(Ok(Ok(fp))) => Ok(fp),
                Ok(Ok(Err(e))) => Err(e),
                Ok(Err(je)) => Err(format!("spawn_blocking join failed: {je}")),
                Err(_elapsed) => Err(format!(
                    "tls handshake did not complete within {:?}",
                    per_call_deadline
                )),
            };

            match fp_result {
                Ok(fp) => match expected {
                    Some(want) if fp == want => return fp,
                    Some(want) => last = format!("fingerprint {fp} != expected {want}"),
                    None => return fp,
                },
                Err(e) => last = e,
            }

            tokio::time::sleep(tokio::time::Duration::from_millis(500)).await;
        }

        panic!(
            "ksbh did not serve a matching cert for SNI {host} within {:?}: {last}",
            timeout
        );
    }

    /// Delete a `ModuleConfiguration` by name. Idempotent: 404s are fine.
    pub async fn delete_module(&self, name: &str) {
        let qualified = self.resource_name(name);
        let api = kube::Api::<ModuleConfiguration>::all(self.kube.clone());
        match api.delete(&qualified, &DeleteParams::default()).await {
            Ok(_) => {}
            Err(kube::Error::Api(resp)) if resp.code == 404 => {}
            Err(error) => panic!("delete ModuleConfiguration/{qualified} failed: {error}"),
        }
    }

    /// Apply (or replace) a `Secret` from a literal PEM cert + key. The
    /// Secret lives in this stack's unique namespace; used by S7 for cert
    /// rotation.
    pub async fn upsert_tls_secret(&self, name: &str, cert_pem: &str, key_pem: &str) {
        let payload = serde_json::json!({
            "apiVersion": "v1",
            "kind": "Secret",
            "metadata": {
                "name": name,
                "namespace": self.namespace,
                "labels": { "test": self.name },
            },
            "type": "kubernetes.io/tls",
            "stringData": {
                "tls.crt": cert_pem,
                "tls.key": key_pem,
            },
        });
        let api = kube::Api::<Secret>::namespaced(self.kube.clone(), &self.namespace);
        api.patch(
            name,
            &PatchParams::apply("test").force(),
            &Patch::Apply(&payload),
        )
        .await
        .unwrap_or_else(|error| {
            panic!("upsert Secret/{name} in {} failed: {error}", self.namespace);
        });
    }

    /// Replace an Ingress with a new spec.
    ///
    /// **Contract:** the caller must pass the **base** host in `spec.rules[].host`
    /// (e.g. `APP_BASE_HOST`). The `apply_document` path suffixes the host for
    /// the per-instance namespace; this function does NOT suffix and will panic
    /// if the supplied host already ends with `-{self.suffix}`.
    pub async fn replace_ingress(&self, name: &str, mut ingress: serde_json::Value) {
        if !ingress.is_object() {
            panic!("replace_ingress expects a JSON object, got: {}", ingress);
        }

        ingress["apiVersion"] = serde_json::Value::String("networking.k8s.io/v1".to_string());
        ingress["kind"] = serde_json::Value::String("Ingress".to_string());

        // The URL (and `metadata.name`) must be the *suffixed* name so it
        // matches the object created by `apply_stack_dir`. Tests call
        // `replace_ingress("multiservice-ingress", ...)` with the base
        // name; the harness adds the per-instance suffix.
        let qualified = self.resource_name(name);

        // Defensive: catch the double-suffixing bug class at runtime.
        // The caller must pass the BASE host; apply_document suffixes it
        // for the per-instance namespace.
        if !self.suffix.is_empty() {
            if let Some(rules) = ingress
                .get("spec")
                .and_then(|s| s.get("rules"))
                .and_then(|r| r.as_array())
            {
                for rule in rules {
                    if let Some(host) = rule.get("host").and_then(|h| h.as_str()) {
                        if host.ends_with(&format!("-{}", self.suffix)) {
                            panic!(
                                "replace_ingress: host '{}' already contains suffix '{}'. \
                                 Pass the BASE host (e.g. APP_BASE_HOST); the harness will not suffix it.",
                                host, self.suffix
                            );
                        }
                    }
                }
            }
        }

        let metadata = ingress
            .as_object_mut()
            .unwrap()
            .entry("metadata".to_string())
            .or_insert_with(|| serde_json::Value::Object(Default::default()));
        if !metadata.is_object() {
            panic!("ingress.metadata must be an object");
        }
        let meta = metadata.as_object_mut().unwrap();

        meta.insert(
            "name".to_string(),
            serde_json::Value::String(qualified.clone()),
        );
        meta.insert(
            "namespace".to_string(),
            serde_json::Value::String(self.namespace.clone()),
        );

        let labels = meta
            .entry("labels".to_string())
            .or_insert_with(|| serde_json::Value::Object(Default::default()));
        if !labels.is_object() {
            panic!("ingress.metadata.labels must be an object");
        }
        labels.as_object_mut().unwrap().insert(
            "test".to_string(),
            serde_json::Value::String(self.name.clone()),
        );

        // Suffix ModuleConfiguration names in ksbh.rs/* annotations so they
        // match the suffixed MC names created by apply_document, and
        // suffix `backend.service.name` so the FQDN the controller builds
        // matches the suffixed Service we actually created.
        if !self.suffix.is_empty() {
            if let Some(ann) = ingress
                .get_mut("metadata")
                .and_then(|m| m.get_mut("annotations"))
                .and_then(|a| a.as_object_mut())
            {
                for key in ["ksbh.rs/modules", "ksbh.rs/excluded-modules"] {
                    if let Some(v) = ann.get_mut(key).and_then(|v| v.as_str()) {
                        let suffixed: Vec<String> = v
                            .split(',')
                            .map(|s| format!("{}-{}", s.trim(), self.suffix))
                            .collect();
                        ann.insert(
                            key.to_string(),
                            serde_json::Value::String(suffixed.join(",")),
                        );
                    }
                }
            }
            apply::suffix_ingress_backends(ingress.as_object_mut().unwrap(), &self.suffix);
        }

        let api = kube::Api::<Ingress>::namespaced(self.kube.clone(), &self.namespace);
        api.patch(
            &qualified,
            &PatchParams::apply("test").force(),
            &Patch::Apply(&ingress),
        )
        .await
        .unwrap_or_else(|error| {
            panic!(
                "replace Ingress/{qualified} in {} failed: {error}",
                self.namespace
            );
        });
    }

    /// Delete every resource this stack created. In the default
    /// unique-namespace mode, drop the entire namespace in a single call
    /// and let k8s garbage-collect the contents. In shared mode, list
    /// resources by `test=<name>` label and delete them per-kind. Either
    /// way, 404s are ignored.
    pub async fn teardown(&self) {
        let dp = DeleteParams::default();
        let test_label = if self.suffix.is_empty() {
            self.name.clone()
        } else {
            format!("{}-{}", self.name, self.suffix)
        };
        let lp = ListParams::default().labels(&format!("test={}", test_label));

        // Cluster-scoped resources survive namespace deletion, so sweep
        // them first — regardless of whether we use a unique namespace.
        let mc_api = kube::Api::<ModuleConfiguration>::all(self.kube.clone());
        match mc_api.list(&lp).await {
            Ok(list) => {
                for mc in &list.items {
                    if let Some(name) = mc.metadata.name.as_deref() {
                        let _ = mc_api.delete(name, &dp).await;
                    }
                }
            }
            Err(e) => warn!("teardown: list ModuleConfiguration failed: {e}"),
        }

        let unique = self.namespace != self.cfg.namespace;
        if unique {
            let api = kube::Api::<Namespace>::all(self.kube.clone());
            match api.delete(&self.namespace, &DeleteParams::default()).await {
                Ok(_) => {}
                Err(kube::Error::Api(resp)) if resp.code == 404 => {}
                Err(error) => {
                    panic!("delete Namespace/{} failed: {error}", self.namespace);
                }
            }
            return;
        }

        for delete_one in teardown::shared_teardown_sweep(&self.kube, &self.namespace, &dp, &lp) {
            delete_one.await;
        }

        tokio::time::sleep(tokio::time::Duration::from_secs(2)).await;
    }

    /// Open a WebSocket connection to `wss://<base><path>` with the given
    /// `Host:` header. Returns the live stream. Used by S1.
    pub async fn open_websocket(
        &self,
        base: &str,
        host: &str,
        path: &str,
    ) -> Result<
        tokio_tungstenite::WebSocketStream<
            tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>,
        >,
        tokio_tungstenite::tungstenite::Error,
    > {
        use tokio_tungstenite::tungstenite::client::IntoClientRequest;

        let url = format!("wss://{base}{path}");
        let mut request = url
            .into_client_request()
            .expect("failed to build tungstenite request from wss URL");
        request
            .headers_mut()
            .insert("Host", host.parse().expect("invalid Host header"));

        let (stream, _response) = tokio_tungstenite::connect_async(request).await?;
        Ok(stream)
    }

    // ---- internals -------------------------------------------------------

    /// Create the unique namespace on the cluster. 409 (AlreadyExists) is
    /// treated as success — re-running the harness on the same suffix is
    /// fine, e.g. when CI retries.
    async fn create_namespace(&self) {
        let api = kube::Api::<Namespace>::all(self.kube.clone());
        let ns = Namespace {
            metadata: ObjectMeta {
                name: Some(self.namespace.clone()),
                labels: Some({
                    let mut m = ::std::collections::BTreeMap::new();
                    m.insert(
                        "test".to_string(),
                        format!("{}-{}", self.name, self.suffix),
                    );
                    m
                }),
                ..Default::default()
            },
            spec: None,
            status: None,
        };
        match api.create(&PostParams::default(), &ns).await {
            Ok(_) => {}
            Err(kube::Error::Api(resp)) if resp.code == 409 => {}
            Err(error) => panic!("create Namespace/{} failed: {error}", self.namespace),
        }
    }
}
