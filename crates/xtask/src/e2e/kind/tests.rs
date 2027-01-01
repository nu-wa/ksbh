//! The kind test cases. They run in order against one KSBH install.

use xshell::cmd;

use super::{
    APPS, CHART_DIR, NAMESPACE,
    cluster::{Cluster, Request},
};

pub(super) fn ingress(
    name: &str,
    class: &str,
    service: &str,
    annotations: &str,
    tls: &str,
) -> String {
    format!(
        r#"apiVersion: networking.k8s.io/v1
kind: Ingress
metadata:
  name: {name}
  namespace: {APPS}
  annotations: {{{annotations}}}
spec:
  ingressClassName: {class}
  {tls}
  rules:
    - host: {name}.test
      http:
        paths:
          - path: /
            pathType: Prefix
            backend:
              service:
                name: {service}
                port:
                  number: 80
"#
    )
}

fn backend(name: &str) -> String {
    format!(
        r#"apiVersion: apps/v1
kind: Deployment
metadata:
  name: {name}
  namespace: {APPS}
spec:
  selector:
    matchLabels: {{app: {name}}}
  template:
    metadata:
      labels: {{app: {name}}}
    spec:
      containers:
        - name: whoami
          image: traefik/whoami:v1.11.0
          args: ["--name={name}"]
---
apiVersion: v1
kind: Service
metadata:
  name: {name}
  namespace: {APPS}
spec:
  selector: {{app: {name}}}
  ports:
    - port: 80
"#
    )
}

pub fn routing(cluster: &Cluster) -> anyhow::Result<()> {
    cluster.apply(&backend("alpha"))?;
    cluster.apply(&backend("beta"))?;
    cluster.kubectl(&[
        "-n",
        APPS,
        "wait",
        "--for=condition=Available",
        "--timeout=180s",
        "deployment",
        "--all",
    ])?;

    cluster.apply(&ingress("alpha", "ksbh", "alpha", "", ""))?;
    cluster.expect_http("alpha.test", "/", 200, "Name: alpha")?;
    println!("  ok  an Ingress routes to its Service");

    cluster.apply(&ingress("beta", "ksbh", "beta", "", ""))?;
    cluster.expect_http("beta.test", "/", 200, "Name: beta")?;
    cluster.expect_http("alpha.test", "/", 200, "Name: alpha")?;
    println!("  ok  two hosts reach their own backends");

    cluster.expect_http("nobody.test", "/", 404, "")?;
    println!("  ok  an unknown host is a 404");

    cluster.apply(&ingress("foreign", "nginx", "alpha", "", ""))?;
    ::std::thread::sleep(::std::time::Duration::from_secs(5));
    cluster.expect_http("foreign.test", "/", 404, "")?;
    println!("  ok  an Ingress of another class is ignored");

    cluster.apply(&ingress("alpha", "ksbh", "beta", "", ""))?;
    cluster.expect_http("alpha.test", "/", 200, "Name: beta")?;
    println!("  ok  changing an Ingress backend applies without a restart");

    cluster.kubectl(&["-n", APPS, "delete", "ingress", "beta"])?;
    cluster.expect_http("beta.test", "/", 404, "")?;
    println!("  ok  deleting an Ingress removes its route");

    cluster.apply(&ingress("late", "ksbh", "late", "", ""))?;
    cluster.expect_http("late.test", "/", 503, "")?;
    println!("  ok  an Ingress whose Service does not exist is a 503");

    cluster.apply(&backend("late"))?;
    cluster.expect_http("late.test", "/", 200, "Name: late")?;
    println!("  ok  creating the Service afterwards makes the route work");
    Ok(())
}

pub fn certificates(cluster: &Cluster, dir: &::std::path::Path) -> anyhow::Result<()> {
    let tls = "tls: [{hosts: [secure.test], secretName: secure-tls}]";
    for generation in ["first", "second"] {
        let cert = dir.join(format!("{generation}.crt"));
        let key = dir.join(format!("{generation}.key"));
        cmd!(cluster.shell, "openssl req -x509 -newkey rsa:2048 -nodes -days 1 -subj /CN=secure.test -addext subjectAltName=DNS:secure.test -keyout {key} -out {cert}")
            .quiet()
            .ignore_stderr()
            .run()?;
        let manifest = cmd!(cluster.shell, "kubectl -n {APPS} create secret tls secure-tls --cert {cert} --key {key} --dry-run=client -o yaml")
            .quiet()
            .read()?;
        cluster.apply(&manifest)?;

        if generation == "first" {
            cluster.apply(&ingress("secure", "ksbh", "alpha", "", tls))?;
            cluster.expect_https("secure.test", &cert, "Name: alpha")?;
            println!("  ok  a certificate from a TLS Secret is served for its host");
        } else {
            cluster.expect_https("secure.test", &cert, "Name: alpha")?;
            println!("  ok  replacing the TLS Secret rotates the certificate without a restart");
        }
    }
    Ok(())
}

pub fn modules(cluster: &Cluster) -> anyhow::Result<()> {
    cluster.apply(
        r#"apiVersion: modules.ksbh.rs/v1
kind: ModuleConfiguration
metadata:
  name: e2e-robots
spec:
  type: robots-dot-txt
  weight: 0
  capabilities: [logging]
  config:
    content: "served-by-the-module"
"#,
    )?;
    let annotation = r#""ksbh.rs/modules": "e2e-robots""#;
    cluster.apply(&ingress("robots", "ksbh", "alpha", annotation, ""))?;
    cluster.expect_http("robots.test", "/robots.txt", 200, "served-by-the-module")?;
    println!("  ok  a ModuleConfiguration runs on the Ingress that selects it");

    cluster.expect_http("robots.test", "/other", 200, "Name: alpha")?;
    println!("  ok  requests the module does not answer still reach the backend");

    cluster.kubectl(&["delete", "moduleconfiguration", "e2e-robots"])?;
    cluster.expect_http("robots.test", "/robots.txt", 503, "Service Unavailable")?;
    println!("  ok  an Ingress that selects a deleted ModuleConfiguration answers 503");

    cluster.apply(&format!(
        r#"apiVersion: v1
kind: Secret
metadata:
  name: pow
  namespace: {APPS}
stringData:
  secret: "0123456789abcdef0123456789abcdef"
  difficulty: "1"
---
apiVersion: modules.ksbh.rs/v1
kind: ModuleConfiguration
metadata:
  name: e2e-pow
spec:
  type: proof-of-work
  weight: 0
  capabilities: [storage, client, clock, logging]
  secretRef:
    name: pow
    namespace: {APPS}
"#
    ))?;
    let annotation = r#""ksbh.rs/modules": "e2e-pow""#;
    cluster.apply(&ingress("pow", "ksbh", "alpha", annotation, ""))?;
    cluster.expect_http("pow.test", "/", 401, "challenge")?;
    println!("  ok  a module reads its configuration from a Secret");
    Ok(())
}

/// Waits for a new KSBH pod to take over, then reconnects to it.
fn reconnect_after_rollout(cluster: &mut Cluster) -> anyhow::Result<()> {
    cluster.kubectl(&[
        "-n",
        NAMESPACE,
        "rollout",
        "status",
        "deployment/ksbh",
        "--timeout=180s",
    ])?;
    // The old pod keeps running through its grace period, and a forward could pick it.
    cluster.kubectl(&[
        "-n",
        NAMESPACE,
        "wait",
        "--for=jsonpath={.status.replicas}=1",
        "--timeout=120s",
        "deployment/ksbh",
    ])?;
    ::std::thread::sleep(::std::time::Duration::from_secs(35));
    cluster.connect()
}

pub fn restart(cluster: &mut Cluster) -> anyhow::Result<()> {
    cluster.kubectl(&["-n", NAMESPACE, "rollout", "restart", "deployment/ksbh"])?;
    reconnect_after_rollout(cluster)?;

    cluster.expect_http("alpha.test", "/", 200, "Name: beta")?;
    cluster.expect_http("late.test", "/", 200, "Name: late")?;
    cluster.expect_http("pow.test", "/", 401, "challenge")?;
    cluster.expect_http("beta.test", "/", 404, "")?;
    cluster.expect_http("gw-alpha.test", "/beta", 200, "Name: beta")?;
    println!("  ok  a new pod rebuilds routes and modules from the cluster");
    Ok(())
}

/// A BackendTLSPolicy with the system CAs, where KSBH's system CAs are the
/// test CA that signed `tls-backend`, mounted through the chart.
pub fn system_ca(cluster: &mut Cluster, dir: &::std::path::Path) -> anyhow::Result<()> {
    let shell = &cluster.shell;
    let from = format!(
        "--from-file=ca.crt={}",
        dir.join("backend-ca.crt").display()
    );
    let config_map = cmd!(
        shell,
        "kubectl -n {NAMESPACE} create configmap system-ca {from} --dry-run=client -o yaml"
    )
    .quiet()
    .read()?;
    cluster.apply(&config_map)?;
    let values = dir.join("system-ca.yaml");
    ::std::fs::write(
        &values,
        "configEnv: {SSL_CERT_FILE: /etc/ksbh-ca/ca.crt}
volumes: [{name: system-ca, configMap: {name: system-ca}}]
volumeMounts: [{name: system-ca, mountPath: /etc/ksbh-ca, readOnly: true}]
",
    )?;
    cmd!(
        shell,
        "helm upgrade ksbh {CHART_DIR} -n {NAMESPACE} --reuse-values --wait --timeout 180s -f {values}"
    )
    .quiet()
    .ignore_stdout()
    .run()?;
    reconnect_after_rollout(cluster)?;

    cluster.apply(&format!(
        r#"apiVersion: gateway.networking.k8s.io/v1
kind: BackendTLSPolicy
metadata:
  name: tls-backend
  namespace: {APPS}
spec:
  targetRefs: [{{group: "", kind: Service, name: tls-backend}}]
  validation: {{hostname: tls-backend.test, wellKnownCACertificates: System}}
"#
    ))?;
    cluster.expect_http("gw-tls-ca.test", "/", 200, "Name: tls-backend")?;
    println!("  ok  a BackendTLSPolicy with the system CAs verifies the backend against them");
    Ok(())
}

/// With the HTTPS redirect on, Ingresses redirect while Gateway routes on an
/// HTTP listener keep serving HTTP, unless a RequestRedirect asks.
pub fn https_redirect(cluster: &mut Cluster) -> anyhow::Result<()> {
    let shell = &cluster.shell;
    cmd!(
        shell,
        "helm upgrade ksbh {CHART_DIR} -n {NAMESPACE} --reuse-values --wait --timeout 180s --set=app.proxy.httpsRedirect=on"
    )
    .quiet()
    .ignore_stdout()
    .run()?;
    reconnect_after_rollout(cluster)?;

    let ingress = Request {
        host: "alpha.test",
        path: "/",
        ..Request::default()
    };
    cluster.expect(&ingress, "301 to https://alpha.test/", |response| {
        response.status == 301 && response.header("location") == Some("https://alpha.test/")
    })?;
    cluster.expect_http("gw-alpha.test", "/", 200, "Name: alpha")?;
    cluster.expect_http("gw-open.test", "/", 301, "")?;
    println!("  ok  with the HTTPS redirect on, Gateway routes redirect only when a filter asks");
    Ok(())
}
