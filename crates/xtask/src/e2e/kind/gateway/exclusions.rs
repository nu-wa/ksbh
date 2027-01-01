//! A route excludes a global module with `ksbh.rs/excluded-modules`, as an Ingress does.

use super::{
    super::{APPS, cluster::Cluster, tests::ingress},
    route, wait_for,
};

const CONDITION: &str = r#"{.status.parents[0].conditions[?(@.type=="ksbh.rs/ModulesExcluded")]"#;

/// The module is a proof of work that answers 401 to every request, so it stands for
/// `private-only`: global, and closing every route that does not opt out.
fn blocker(enforced: bool) -> String {
    format!(
        r#"apiVersion: v1
kind: Secret
metadata:
  name: gw-block
  namespace: {APPS}
stringData:
  secret: "0123456789abcdef0123456789abcdef"
  difficulty: "1"
---
apiVersion: modules.ksbh.rs/v1
kind: ModuleConfiguration
metadata:
  name: e2e-gw-block
spec:
  type: proof-of-work
  weight: 0
  global: true
  enforced: {enforced}
  capabilities: [storage, client, clock, logging]
  secretRef:
    name: gw-block
    namespace: {APPS}
"#
    )
}

pub fn run(cluster: &Cluster) -> anyhow::Result<()> {
    let rules = "    - backendRefs: [{name: alpha, port: 80}]\n";
    let annotated = |name: &str, modules: &str| {
        let namespace = format!("  namespace: {APPS}\n");
        let annotation =
            format!("{namespace}  annotations:\n    ksbh.rs/excluded-modules: \"{modules}\"\n");
        route(name, "edge", rules).replacen(&namespace, &annotation, 1)
    };

    cluster.apply(&blocker(false))?;
    cluster.apply(&route("gw-closed", "edge", rules))?;
    cluster.apply(&annotated("gw-open", "e2e-gw-block"))?;
    cluster.apply(&annotated("gw-typo", "e2e-gw-blok"))?;
    cluster.apply(&annotated("gw-empty", ""))?;
    cluster.expect_http("gw-closed.test", "/", 401, "challenge")?;
    println!("  ok  a global module closes an HTTPRoute that does not opt out");
    cluster.expect_http("gw-open.test", "/", 200, "Name: alpha")?;
    println!("  ok  `ksbh.rs/excluded-modules` opens an HTTPRoute to a global module");

    wait_for(
        cluster,
        "httproute/gw-open",
        &format!("{CONDITION}.reason}}"),
        "Excluded",
    )?;
    println!("  ok  the route's status says which modules it excludes");

    cluster.expect_http("gw-typo.test", "/", 401, "challenge")?;
    cluster.expect_http("gw-empty.test", "/", 401, "challenge")?;
    for name in ["gw-typo", "gw-empty"] {
        wait_for(
            cluster,
            &format!("httproute/{name}"),
            &format!("{CONDITION}.reason}}"),
            "Ignored",
        )?;
    }
    println!("  ok  an unknown name or an empty value excludes nothing and is reported");

    // A module callback runs the route's chain: exclusions apply to it as to any request. The
    // probe is the callback module. It lets the request through, so an open route answers 404.
    cluster.apply(
        r#"apiVersion: modules.ksbh.rs/v1
kind: ModuleConfiguration
metadata:
  name: e2e-gw-probe
spec:
  type: robots-dot-txt
  weight: 0
  capabilities: [logging]
  config:
    content: "probe"
"#,
    )?;
    let callback = "/_ksbh/modules/e2e-gw-probe/callback";
    cluster.expect_http("gw-closed.test", callback, 401, "challenge")?;
    cluster.expect_http("gw-typo.test", callback, 401, "challenge")?;
    cluster.expect_http("gw-open.test", callback, 404, "")?;
    println!("  ok  a module callback on an HTTPRoute follows the route's exclusions");

    // The same for an Ingress.
    let excluded = r#""ksbh.rs/excluded-modules": "e2e-gw-block""#;
    cluster.apply(&ingress("ing-closed", "ksbh", "alpha", "", ""))?;
    cluster.apply(&ingress("ing-open", "ksbh", "alpha", excluded, ""))?;
    cluster.expect_http("ing-closed.test", "/", 401, "challenge")?;
    cluster.expect_http("ing-open.test", "/", 200, "Name: alpha")?;
    cluster.expect_http("ing-closed.test", callback, 401, "challenge")?;
    cluster.expect_http("ing-open.test", callback, 404, "")?;
    println!("  ok  `ksbh.rs/excluded-modules` and module callbacks work on an Ingress");

    // A module the route enables itself also runs on the callback, with the global one excluded.
    cluster.apply(&format!(
        r#"apiVersion: modules.ksbh.rs/v1
kind: ModuleConfiguration
metadata:
  name: e2e-gw-gate
spec:
  type: proof-of-work
  weight: 0
  capabilities: [storage, client, clock, logging]
  secretRef:
    name: gw-block
    namespace: {APPS}
"#
    ))?;
    let gated = r#"    - filters:
        - type: ExtensionRef
          extensionRef: {group: modules.ksbh.rs, kind: ModuleConfiguration, name: e2e-gw-gate}
      backendRefs: [{name: alpha, port: 80}]
"#;
    let namespace = format!("  namespace: {APPS}\n");
    let annotation =
        format!("{namespace}  annotations:\n    ksbh.rs/excluded-modules: \"e2e-gw-block\"\n");
    cluster.apply(&route("gw-gated", "edge", gated).replacen(&namespace, &annotation, 1))?;
    let both = r#""ksbh.rs/modules": "e2e-gw-gate", "ksbh.rs/excluded-modules": "e2e-gw-block""#;
    cluster.apply(&ingress("ing-gated", "ksbh", "alpha", both, ""))?;
    cluster.expect_http("gw-gated.test", callback, 401, "challenge")?;
    cluster.expect_http("ing-gated.test", callback, 401, "challenge")?;
    println!(
        "  ok  a module the route enables runs on its callback, on an HTTPRoute and an Ingress"
    );
    cluster.kubectl(&["-n", APPS, "delete", "httproute", "gw-gated"])?;
    cluster.kubectl(&["delete", "moduleconfiguration", "e2e-gw-gate"])?;
    for name in ["ing-closed", "ing-open", "ing-gated"] {
        cluster.kubectl(&["-n", APPS, "delete", "ingress", name])?;
    }
    cluster.kubectl(&["delete", "moduleconfiguration", "e2e-gw-probe"])?;

    // The module becomes enforced, and a route made now names it.
    cluster.apply(&blocker(true))?;
    cluster.apply(&annotated("gw-locked", "e2e-gw-block"))?;
    cluster.expect_http("gw-locked.test", "/", 401, "challenge")?;
    cluster.expect_http("gw-open.test", "/", 401, "challenge")?;
    wait_for(
        cluster,
        "httproute/gw-locked",
        &format!("{CONDITION}.message}}"),
        "no module is excluded. Ignored: e2e-gw-block is enforced and cannot be excluded",
    )?;
    println!("  ok  an enforced module cannot be excluded, and the status says so");

    cluster.kubectl(&["delete", "moduleconfiguration", "e2e-gw-block"])?;
    cluster.expect_http("gw-closed.test", "/", 200, "Name: alpha")?;
    for name in ["gw-closed", "gw-open", "gw-typo", "gw-empty", "gw-locked"] {
        cluster.kubectl(&["-n", APPS, "delete", "httproute", name])?;
    }
    cluster.kubectl(&["-n", APPS, "delete", "secret", "gw-block"])?;
    Ok(())
}
