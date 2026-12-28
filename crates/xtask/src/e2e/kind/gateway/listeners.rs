//! Listeners: one without a hostname, HTTP and HTTPS on one host, and one
//! that selects namespaces by label.

use xshell::cmd;

use super::{
    super::{APPS, cluster::Cluster},
    TEAM,
};

pub fn run(cluster: &Cluster, dir: &::std::path::Path) -> anyhow::Result<()> {
    open_listeners(cluster, dir)?;
    namespace_selector(cluster)
}

/// A Gateway whose listeners name no hostname, and one that takes routes from
/// namespaces labelled `team: shop`.
fn open_gateway() -> String {
    format!(
        r#"apiVersion: gateway.networking.k8s.io/v1
kind: Gateway
metadata:
  name: open
  namespace: {APPS}
spec:
  gatewayClassName: ksbh
  listeners:
    - name: http
      protocol: HTTP
      port: 80
    - name: https
      protocol: HTTPS
      port: 443
      tls:
        certificateRefs: [{{name: gw-open-tls}}]
    - name: team
      protocol: HTTP
      port: 8080
      allowedRoutes:
        namespaces:
          from: Selector
          selector: {{matchLabels: {{team: shop}}}}
"#
    )
}

/// An HTTPS listener without a hostname serves the names in its certificate,
/// and the same host redirects to HTTPS on the HTTP listener.
fn open_listeners(cluster: &Cluster, dir: &::std::path::Path) -> anyhow::Result<()> {
    let cert = dir.join("gw-open.crt");
    let key = dir.join("gw-open.key");
    cmd!(cluster.shell, "openssl req -x509 -newkey rsa:2048 -nodes -days 1 -subj /CN=gw-open.test -addext subjectAltName=DNS:gw-open.test -keyout {key} -out {cert}")
        .quiet()
        .ignore_stderr()
        .run()?;
    let manifest = cmd!(cluster.shell, "kubectl -n {APPS} create secret tls gw-open-tls --cert {cert} --key {key} --dry-run=client -o yaml")
        .quiet()
        .read()?;
    cluster.apply(&manifest)?;
    cluster.apply(&open_gateway())?;
    cluster.apply(&format!(
        r#"apiVersion: gateway.networking.k8s.io/v1
kind: HTTPRoute
metadata:
  name: gw-open-redirect
  namespace: {APPS}
spec:
  parentRefs: [{{name: open, sectionName: http}}]
  hostnames: [gw-open.test]
  rules:
    - filters: [{{type: RequestRedirect, requestRedirect: {{scheme: https, statusCode: 301}}}}]
---
apiVersion: gateway.networking.k8s.io/v1
kind: HTTPRoute
metadata:
  name: gw-open
  namespace: {APPS}
spec:
  parentRefs: [{{name: open, sectionName: https}}]
  hostnames: [gw-open.test]
  rules:
    - backendRefs: [{{name: beta, port: 80}}]
"#
    ))?;
    cluster.expect_https("gw-open.test", &cert, "Name: beta")?;
    println!("  ok  an HTTPS listener without a hostname serves the names in its certificate");
    cluster.expect_http("gw-open.test", "/", 301, "")?;
    println!("  ok  a host can redirect to HTTPS on HTTP and serve its backend on HTTPS");
    Ok(())
}

/// A listener that selects namespaces takes routes only from namespaces whose
/// labels match, and drops them when the labels change.
fn namespace_selector(cluster: &Cluster) -> anyhow::Result<()> {
    cluster.apply(&format!(
        r#"apiVersion: v1
kind: Namespace
metadata:
  name: {TEAM}
  labels: {{team: shop}}
---
apiVersion: gateway.networking.k8s.io/v1
kind: HTTPRoute
metadata:
  name: gw-team
  namespace: {TEAM}
spec:
  parentRefs: [{{name: open, namespace: {APPS}, sectionName: team}}]
  hostnames: [gw-team.test]
  rules:
    - backendRefs: [{{name: missing, port: 80}}]
"#
    ))?;
    // The route's Service does not exist, so an attached route answers 500.
    cluster.expect_http("gw-team.test", "/", 500, "")?;
    println!("  ok  a listener takes routes from a namespace whose labels it selects");

    cross_namespace_backend(cluster)?;

    cluster.kubectl(&["label", "namespace", TEAM, "team=blog", "--overwrite"])?;
    cluster.expect_http("gw-team.test", "/", 404, "")?;
    let reason = r#"{.status.parents[0].conditions[?(@.type=="Accepted")].reason}"#;
    let condition = format!("--for=jsonpath={reason}=NotAllowedByListeners");
    cluster.kubectl(&[
        "-n",
        TEAM,
        "wait",
        &condition,
        "--timeout=60s",
        "httproute/gw-team",
    ])?;
    println!("  ok  relabelling the namespace detaches its routes");
    Ok(())
}

/// A route uses a Service in another namespace only once a ReferenceGrant
/// there allows it.
fn cross_namespace_backend(cluster: &Cluster) -> anyhow::Result<()> {
    cluster.apply(&format!(
        r#"apiVersion: gateway.networking.k8s.io/v1
kind: HTTPRoute
metadata:
  name: gw-cross
  namespace: {TEAM}
spec:
  parentRefs: [{{name: open, namespace: {APPS}, sectionName: team}}]
  hostnames: [gw-cross.test]
  rules:
    - backendRefs: [{{name: alpha, namespace: {APPS}, port: 80}}]
"#
    ))?;
    cluster.expect_http("gw-cross.test", "/", 500, "")?;
    let reason = r#"{.status.parents[0].conditions[?(@.type=="ResolvedRefs")].reason}"#;
    let condition = format!("--for=jsonpath={reason}=RefNotPermitted");
    cluster.kubectl(&[
        "-n",
        TEAM,
        "wait",
        &condition,
        "--timeout=60s",
        "httproute/gw-cross",
    ])?;
    println!("  ok  a Service in another namespace is refused without a ReferenceGrant");

    cluster.apply(&format!(
        r#"apiVersion: gateway.networking.k8s.io/v1
kind: ReferenceGrant
metadata:
  name: team-to-alpha
  namespace: {APPS}
spec:
  from: [{{group: gateway.networking.k8s.io, kind: HTTPRoute, namespace: {TEAM}}}]
  to: [{{group: "", kind: Service, name: alpha}}]
"#
    ))?;
    cluster.expect_http("gw-cross.test", "/", 200, "Name: alpha")?;
    println!("  ok  a ReferenceGrant lets a route use a Service in its namespace");
    Ok(())
}
