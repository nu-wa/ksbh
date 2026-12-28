//! BackendTLSPolicy cases: a plain HTTP backend, where a policy shows up as a
//! failed TLS handshake, and a backend serving TLS with a test CA.

use xshell::cmd;

use super::{
    super::{APPS, cluster::Cluster},
    route, wait_for,
};

/// A policy named after the Service it targets.
fn policy(service: &str, validation: &str) -> String {
    format!(
        r#"apiVersion: gateway.networking.k8s.io/v1
kind: BackendTLSPolicy
metadata:
  name: {service}
  namespace: {APPS}
spec:
  targetRefs: [{{group: "", kind: Service, name: {service}}}]
  validation: {validation}
"#
    )
}

pub fn run(cluster: &Cluster, dir: &::std::path::Path) -> anyhow::Result<()> {
    // A Service of its own for the alpha pods, so the policies here touch no
    // other case.
    cluster.apply(&format!(
        r#"apiVersion: v1
kind: Service
metadata:
  name: tls-alpha
  namespace: {APPS}
spec:
  selector: {{app: alpha}}
  ports:
    - port: 80
"#
    ))?;
    cluster.apply(&policy(
        "tls-alpha",
        "{hostname: tls-alpha.test, wellKnownCACertificates: System}",
    ))?;
    let rules = "    - backendRefs: [{name: tls-alpha, port: 80}]\n";
    cluster.apply(&route("gw-tls", "edge", rules))?;
    cluster.expect_http("gw-tls.test", "/", 502, "")?;
    println!("  ok  a BackendTLSPolicy makes KSBH speak TLS to the Service");

    let accepted = |field: &str| {
        format!(r#"{{.status.ancestors[0].conditions[?(@.type=="Accepted")].{field}}}"#)
    };
    let ancestor = "{.status.ancestors[0].ancestorRef.name}";
    wait_for(cluster, "backendtlspolicy/tls-alpha", ancestor, "edge")?;
    wait_for(
        cluster,
        "backendtlspolicy/tls-alpha",
        &accepted("status"),
        "True",
    )?;
    println!("  ok  a BackendTLSPolicy KSBH follows is Accepted for the Gateway its routes use");

    // A newer policy for the same Service loses to the older one.
    let late = policy(
        "tls-alpha",
        "{hostname: other.test, wellKnownCACertificates: System}",
    )
    .replacen("name: tls-alpha\n", "name: tls-alpha-late\n", 1);
    cluster.apply(&late)?;
    wait_for(
        cluster,
        "backendtlspolicy/tls-alpha-late",
        &accepted("reason"),
        "Conflicted",
    )?;
    cluster.kubectl(&["-n", APPS, "delete", "backendtlspolicy", "tls-alpha-late"])?;
    println!("  ok  a newer BackendTLSPolicy for the same Service is Conflicted");

    cluster.apply(&policy(
        "tls-alpha",
        "{hostname: tls-alpha.test, caCertificateRefs: [{group: \"\", kind: ConfigMap, name: missing-ca}]}",
    ))?;
    let partial = r#"{.status.parents[0].conditions[?(@.type=="PartiallyInvalid")].reason}"#;
    wait_for(cluster, "httproute/gw-tls", partial, "UnsupportedValue")?;
    wait_for(
        cluster,
        "backendtlspolicy/tls-alpha",
        &accepted("reason"),
        "NoValidCACertificate",
    )?;
    let resolved = r#"{.status.ancestors[0].conditions[?(@.type=="ResolvedRefs")].reason}"#;
    wait_for(
        cluster,
        "backendtlspolicy/tls-alpha",
        resolved,
        "InvalidCACertificateRef",
    )?;
    cluster.expect_http("gw-tls.test", "/", 500, "")?;
    println!(
        "  ok  a BackendTLSPolicy whose CA ConfigMap is missing makes the backend unavailable"
    );

    cluster.kubectl(&["-n", APPS, "delete", "backendtlspolicy", "tls-alpha"])?;
    cluster.expect_http("gw-tls.test", "/", 200, "Name: alpha")?;
    println!("  ok  deleting the BackendTLSPolicy brings back plain HTTP");

    own_ca(cluster, dir)
}

/// A backend whose certificate a test CA signs, for `tls-backend.test`, any
/// name under `mesh.test`, and a SPIFFE ID.
fn own_ca(cluster: &Cluster, dir: &::std::path::Path) -> anyhow::Result<()> {
    let shell = &cluster.shell;
    let ca_key = dir.join("backend-ca.key");
    let ca = dir.join("backend-ca.crt");
    let other_key = dir.join("other-ca.key");
    let other = dir.join("other-ca.crt");
    let key = dir.join("tls-backend.key");
    let request = dir.join("tls-backend.csr");
    let cert = dir.join("tls-backend.crt");
    let extensions = dir.join("tls-backend.ext");
    ::std::fs::write(
        &extensions,
        "subjectAltName=DNS:tls-backend.test,DNS:*.mesh.test,URI:spiffe://e2e/ns/apps/sa/tls-backend\n",
    )?;
    for (key, cert, name) in [
        (&ca_key, &ca, "e2e-backend-ca"),
        (&other_key, &other, "e2e-other-ca"),
    ] {
        let subject = format!("/CN={name}");
        cmd!(shell, "openssl req -x509 -newkey rsa:2048 -nodes -days 1 -subj {subject} -keyout {key} -out {cert}")
            .quiet()
            .ignore_stderr()
            .run()?;
    }
    cmd!(shell, "openssl req -newkey rsa:2048 -nodes -subj /CN=tls-backend.test -keyout {key} -out {request}")
        .quiet()
        .ignore_stderr()
        .run()?;
    cmd!(shell, "openssl x509 -req -in {request} -CA {ca} -CAkey {ca_key} -CAcreateserial -days 1 -extfile {extensions} -out {cert}")
        .quiet()
        .ignore_stderr()
        .run()?;
    let secret = cmd!(shell, "kubectl -n {APPS} create secret tls tls-backend --cert {cert} --key {key} --dry-run=client -o yaml")
        .quiet()
        .read()?;
    cluster.apply(&secret)?;
    cluster.apply(&format!(
        r#"apiVersion: apps/v1
kind: Deployment
metadata:
  name: tls-backend
  namespace: {APPS}
spec:
  selector:
    matchLabels: {{app: tls-backend}}
  template:
    metadata:
      labels: {{app: tls-backend}}
    spec:
      containers:
        - name: whoami
          image: traefik/whoami:v1.11.0
          args: ["--name=tls-backend", "--port=8443", "--cert=/certs/tls.crt", "--key=/certs/tls.key"]
          volumeMounts: [{{name: certs, mountPath: /certs}}]
      volumes: [{{name: certs, secret: {{secretName: tls-backend}}}}]
---
apiVersion: v1
kind: Service
metadata:
  name: tls-backend
  namespace: {APPS}
spec:
  selector: {{app: tls-backend}}
  ports:
    - port: 8443
"#
    ))?;
    cluster.kubectl(&[
        "-n",
        APPS,
        "wait",
        "--for=condition=Available",
        "--timeout=180s",
        "deployment/tls-backend",
    ])?;

    // The ConfigMap first holds a CA that did not sign the backend.
    let config_map = |file: &::std::path::Path| -> anyhow::Result<String> {
        let from = format!("--from-file=ca.crt={}", file.display());
        Ok(cmd!(
            shell,
            "kubectl -n {APPS} create configmap backend-ca {from} --dry-run=client -o yaml"
        )
        .quiet()
        .read()?)
    };
    let validation = |hostname: &str, names: &str| {
        format!(
            "{{hostname: {hostname}, subjectAltNames: [{names}], caCertificateRefs: [{{group: \"\", kind: ConfigMap, name: backend-ca}}]}}"
        )
    };
    cluster.apply(&config_map(&other)?)?;
    cluster.apply(&policy("tls-backend", &validation("tls-backend.test", "")))?;
    let rules = "    - backendRefs: [{name: tls-backend, port: 8443}]\n";
    cluster.apply(&route("gw-tls-ca", "edge", rules))?;
    cluster.expect_http("gw-tls-ca.test", "/", 502, "")?;
    println!("  ok  a backend certificate that the policy's CA did not sign is refused");

    cluster.apply(&config_map(&ca)?)?;
    cluster.expect_http("gw-tls-ca.test", "/", 200, "Name: tls-backend")?;
    println!(
        "  ok  a BackendTLSPolicy verifies the backend with the CA in its ConfigMap, and follows changes to it"
    );

    cluster.apply(&policy("tls-backend", &validation("wrong.test", "")))?;
    cluster.expect_http("gw-tls-ca.test", "/", 502, "")?;
    println!("  ok  a backend certificate for another hostname is refused");

    // With subjectAltNames, the hostname is only sent as SNI.
    let names = "{type: Hostname, hostname: api.mesh.test}";
    cluster.apply(&policy("tls-backend", &validation("wrong.test", names)))?;
    cluster.expect_http("gw-tls-ca.test", "/", 200, "Name: tls-backend")?;
    println!(
        "  ok  a backend certificate holding a subjectAltName is accepted, through a wildcard"
    );

    let names = "{type: URI, uri: \"spiffe://e2e/ns/apps/sa/other\"}";
    cluster.apply(&policy(
        "tls-backend",
        &validation("tls-backend.test", names),
    ))?;
    cluster.expect_http("gw-tls-ca.test", "/", 502, "")?;
    println!(
        "  ok  a backend certificate holding none of the subjectAltNames is refused, even for its hostname"
    );

    let names = "{type: URI, uri: \"spiffe://e2e/ns/apps/sa/tls-backend\"}";
    cluster.apply(&policy("tls-backend", &validation("wrong.test", names)))?;
    cluster.expect_http("gw-tls-ca.test", "/", 200, "Name: tls-backend")?;
    println!("  ok  a backend certificate holding a URI subjectAltName is accepted");

    // cert-manager keeps CAs in Secrets.
    let from = format!("--from-file=ca.crt={}", ca.display());
    let secret = cmd!(
        shell,
        "kubectl -n {APPS} create secret generic backend-ca {from} --dry-run=client -o yaml"
    )
    .quiet()
    .read()?;
    cluster.apply(&secret)?;
    let references =
        |refs: &str| format!("{{hostname: tls-backend.test, caCertificateRefs: [{refs}]}}");
    let secret_ref = "{group: \"\", kind: Secret, name: backend-ca}";
    cluster.apply(&policy("tls-backend", &references(secret_ref)))?;
    cluster.expect_http("gw-tls-ca.test", "/", 200, "Name: tls-backend")?;
    println!("  ok  a BackendTLSPolicy takes its CA from a Secret");

    // One invalid reference fails the connections, but leaves the policy Accepted.
    let refs = format!("{secret_ref}, {{group: \"\", kind: ConfigMap, name: missing-ca}}");
    cluster.apply(&policy("tls-backend", &references(&refs)))?;
    cluster.expect_http("gw-tls-ca.test", "/", 500, "")?;
    let condition = |kind: &str, field: &str| {
        format!(r#"{{.status.ancestors[0].conditions[?(@.type=="{kind}")].{field}}}"#)
    };
    let object = "backendtlspolicy/tls-backend";
    wait_for(
        cluster,
        object,
        &condition("ResolvedRefs", "reason"),
        "InvalidCACertificateRef",
    )?;
    wait_for(cluster, object, &condition("Accepted", "status"), "True")?;
    println!(
        "  ok  a BackendTLSPolicy with one invalid CA reference stays Accepted, and its backends answer 500"
    );
    Ok(())
}
