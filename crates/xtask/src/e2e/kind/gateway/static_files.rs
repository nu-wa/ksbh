//! A rule whose backendRef is KSBH's static files, as the resource backend of an Ingress is.

use super::{
    super::{APPS, NAMESPACE, cluster::Cluster},
    route, wait_for,
};

const RESOLVED: &str = r#"{.status.parents[0].conditions[?(@.type=="ResolvedRefs")]"#;

pub fn run(cluster: &Cluster) -> anyhow::Result<()> {
    // The files of a host are in a folder of that name.
    let write = "mkdir -p /app/data/static/gw-static.test \
        && echo static-through-the-gateway > /app/data/static/gw-static.test/page.txt";
    cluster.kubectl(&[
        "-n",
        NAMESPACE,
        "exec",
        "deploy/ksbh",
        "--",
        "sh",
        "-c",
        write,
    ])?;

    let rules = "    - backendRefs: [{group: ksbh.rs, kind: Static, name: default}]\n";
    cluster.apply(&route("gw-static", "edge", rules))?;
    cluster.expect_http(
        "gw-static.test",
        "/page.txt",
        200,
        "static-through-the-gateway",
    )?;
    cluster.expect_http("gw-static.test", "/missing.txt", 404, "")?;
    wait_for(
        cluster,
        "httproute/gw-static",
        &format!("{RESOLVED}.status}}"),
        "True",
    )?;
    println!("  ok  a Static backendRef serves the static files of the host");

    let rules = "    - backendRefs: [{group: ksbh.rs, kind: Static, name: other}]\n";
    cluster.apply(&route("gw-static-bad", "edge", rules))?;
    cluster.expect_http("gw-static-bad.test", "/page.txt", 500, "")?;
    wait_for(
        cluster,
        "httproute/gw-static-bad",
        &format!("{RESOLVED}.reason}}"),
        "InvalidKind",
    )?;
    println!("  ok  a Static backendRef with another name answers 500 and is reported");

    for name in ["gw-static", "gw-static-bad"] {
        cluster.kubectl(&["-n", APPS, "delete", "httproute", name])?;
    }
    cluster.kubectl(&[
        "-n",
        NAMESPACE,
        "exec",
        "deploy/ksbh",
        "--",
        "rm",
        "-rf",
        "/app/data/static/gw-static.test",
    ])?;
    Ok(())
}
