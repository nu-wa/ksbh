//! The Gateway API test cases. They reuse the `alpha` and `beta` backends from the routing cases.

use xshell::cmd;

use super::{APPS, cluster::Cluster};

mod backend_tls;
mod exclusions;
mod filters;
mod listeners;
mod matching;
mod static_files;

/// A namespace whose routes attach only while it carries the `team: shop` label.
pub const TEAM: &str = "ksbh-e2e-team";

/// A GatewayClass for KSBH, and one of another controller.
const CLASSES: &str = r#"apiVersion: gateway.networking.k8s.io/v1
kind: GatewayClass
metadata:
  name: ksbh
spec:
  controllerName: ksbh.rs/gateway-controller
---
apiVersion: gateway.networking.k8s.io/v1
kind: GatewayClass
metadata:
  name: other
spec:
  controllerName: example.com/other-controller
"#;

fn gateway(name: &str, class: &str) -> String {
    format!(
        r#"apiVersion: gateway.networking.k8s.io/v1
kind: Gateway
metadata:
  name: {name}
  namespace: {APPS}
spec:
  gatewayClassName: {class}
  listeners:
    - name: http
      protocol: HTTP
      port: 80
    - name: https
      protocol: HTTPS
      port: 443
      hostname: gw-secure.test
      tls:
        certificateRefs: [{{name: gw-secure-tls}}]
"#
    )
}

fn route(name: &str, gateway: &str, rules: &str) -> String {
    format!(
        r#"apiVersion: gateway.networking.k8s.io/v1
kind: HTTPRoute
metadata:
  name: {name}
  namespace: {APPS}
spec:
  parentRefs: [{{name: {gateway}}}]
  hostnames: [{name}.test]
  rules:
{rules}"#
    )
}

/// Waits until `jsonpath` on `object`, in the apps namespace, reads `value`.
fn wait_for(cluster: &Cluster, object: &str, jsonpath: &str, value: &str) -> anyhow::Result<()> {
    let condition = format!("--for=jsonpath={jsonpath}={value}");
    cluster.kubectl(&["-n", APPS, "wait", &condition, "--timeout=60s", object])?;
    Ok(())
}

pub fn gateway_api(cluster: &Cluster, dir: &::std::path::Path) -> anyhow::Result<()> {
    cluster.apply(CLASSES)?;
    cluster.apply(&gateway("edge", "ksbh"))?;
    cluster.apply(&gateway("foreign", "other"))?;

    let rules = r#"    - backendRefs: [{name: alpha, port: 80}]
    - matches: [{path: {type: PathPrefix, value: /beta}}]
      backendRefs: [{name: beta, port: 80}]
"#;
    cluster.apply(&route("gw-alpha", "edge", rules))?;
    cluster.expect_http("gw-alpha.test", "/", 200, "Name: alpha")?;
    cluster.expect_http("gw-alpha.test", "/beta/x", 200, "Name: beta")?;
    println!("  ok  an HTTPRoute routes paths to their Services");

    matching::run(cluster)?;

    let accepted = r#"{.status.conditions[?(@.type=="Accepted")].status}"#;
    wait_for(cluster, "gatewayclass/ksbh", accepted, "True")?;
    let programmed = r#"{.status.conditions[?(@.type=="Programmed")].status}"#;
    wait_for(cluster, "gateway/edge", programmed, "True")?;
    let cluster_ip = cluster.kubectl(&[
        "-n",
        super::NAMESPACE,
        "get",
        "service",
        "ksbh",
        "-o",
        "jsonpath={.spec.clusterIP}",
    ])?;
    wait_for(
        cluster,
        "gateway/edge",
        "{.status.addresses[0].value}",
        cluster_ip.trim(),
    )?;
    println!("  ok  a Gateway reports the address of KSBH's Service");
    let route_accepted = r#"{.status.parents[0].conditions[?(@.type=="Accepted")].status}"#;
    wait_for(cluster, "httproute/gw-alpha", route_accepted, "True")?;
    println!("  ok  KSBH reports its GatewayClass, Gateway, and HTTPRoute as accepted");

    let rules = "    - backendRefs: [{name: alpha, port: 80}]\n";
    cluster.apply(&route("gw-foreign", "foreign", rules))?;
    ::std::thread::sleep(::std::time::Duration::from_secs(5));
    cluster.expect_http("gw-foreign.test", "/", 404, "")?;
    let parents = cluster.kubectl(&[
        "-n",
        APPS,
        "get",
        "httproute",
        "gw-foreign",
        "-o",
        "jsonpath={.status.parents}",
    ])?;
    anyhow::ensure!(
        parents.trim().is_empty(),
        "KSBH wrote status on a route of another class: {parents}"
    );
    println!("  ok  an HTTPRoute on a Gateway of another class is ignored");

    filters::run(cluster)?;
    exclusions::run(cluster)?;
    static_files::run(cluster)?;

    cluster.apply(&format!(
        r#"apiVersion: gateway.networking.k8s.io/v1
kind: HTTPRoute
metadata:
  name: gw-mismatch
  namespace: {APPS}
spec:
  parentRefs: [{{name: edge, sectionName: https}}]
  hostnames: [gw-mismatch.test]
  rules:
    - backendRefs: [{{name: alpha, port: 80}}]
"#
    ))?;
    let reason = r#"{.status.parents[0].conditions[?(@.type=="Accepted")].reason}"#;
    wait_for(
        cluster,
        "httproute/gw-mismatch",
        reason,
        "NoMatchingListenerHostname",
    )?;
    cluster.expect_http("gw-mismatch.test", "/", 404, "")?;
    println!("  ok  a route whose hostnames match no listener is refused with a reason");

    cluster.apply(
        r#"apiVersion: modules.ksbh.rs/v1
kind: ModuleConfiguration
metadata:
  name: e2e-gw-robots
spec:
  type: robots-dot-txt
  weight: 0
  capabilities: [logging]
  config:
    content: "served-through-the-gateway"
"#,
    )?;
    let rules = r#"    - filters:
        - type: ExtensionRef
          extensionRef: {group: modules.ksbh.rs, kind: ModuleConfiguration, name: e2e-gw-robots}
      backendRefs: [{name: alpha, port: 80}]
"#;
    cluster.apply(&route("gw-robots", "edge", rules))?;
    cluster.expect_http(
        "gw-robots.test",
        "/robots.txt",
        200,
        "served-through-the-gateway",
    )?;
    println!("  ok  an ExtensionRef filter runs its ModuleConfiguration");

    let cert = dir.join("gw-secure.crt");
    let key = dir.join("gw-secure.key");
    cmd!(cluster.shell, "openssl req -x509 -newkey rsa:2048 -nodes -days 1 -subj /CN=gw-secure.test -addext subjectAltName=DNS:gw-secure.test -keyout {key} -out {cert}")
        .quiet()
        .ignore_stderr()
        .run()?;
    let manifest = cmd!(cluster.shell, "kubectl -n {APPS} create secret tls gw-secure-tls --cert {cert} --key {key} --dry-run=client -o yaml")
        .quiet()
        .read()?;
    cluster.apply(&manifest)?;
    let rules = "    - backendRefs: [{name: beta, port: 80}]\n";
    cluster.apply(&route("gw-secure", "edge", rules))?;
    cluster.expect_https("gw-secure.test", &cert, "Name: beta")?;
    let attached = r#"{.status.listeners[?(@.name=="https")].attachedRoutes}"#;
    wait_for(cluster, "gateway/edge", attached, "1")?;
    println!("  ok  a Gateway listener serves the certificate from its TLS Secret");

    cluster.kubectl(&["-n", APPS, "delete", "httproute", "gw-robots"])?;
    cluster.expect_http("gw-robots.test", "/", 404, "")?;
    println!("  ok  deleting an HTTPRoute removes its routes");

    listeners::run(cluster, dir)?;
    backend_tls::run(cluster, dir)
}
