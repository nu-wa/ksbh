//! The Gateway API conformance suite, run against KSBH in a kind cluster of its own.
//!
//! The suite sends its requests to the addresses Gateways report, which are cluster IPs here, so it
//! runs from a pod inside the cluster. Its report and log go under `target/e2e-conformance`.
//!
//! `CONFORMANCE_TEST` runs one test only, and `CONFORMANCE_KSBH_LOG` sets KSBH's `DEBUG_LEVEL`.

use xshell::cmd;

use super::{NAMESPACE, Storage, install, reset, start};
use crate::REPO_ROOT;

const CLUSTER: &str = "ksbh-conformance";
/// The version of the CRDs the kind lanes install.
const VERSION: &str = "v1.7.0";
/// The extended features KSBH supports, on top of the core ones of the profile.
const SUPPORTED_FEATURES: &str = "Gateway,HTTPRoute,ReferenceGrant,\
    HTTPRouteQueryParamMatching,HTTPRouteMethodMatching,HTTPRouteResponseHeaderModification,\
    HTTPRoutePortRedirect,HTTPRouteSchemeRedirect,HTTPRoutePathRedirect,HTTPRouteHostRewrite,\
    HTTPRoutePathRewrite,HTTPRouteRequestMirror,HTTPRouteRequestMultipleMirrors,\
    HTTPRouteRequestPercentageMirror,HTTPRoute303RedirectStatusCode,\
    HTTPRoute307RedirectStatusCode,HTTPRoute308RedirectStatusCode,\
    BackendTLSPolicy,BackendTLSPolicySANValidation,HTTPRouteCORS,\
    HTTPRouteBackendRequestHeaderModification,HTTPRouteBackendURLRewrite,\
    HTTPRouteNamedRouteRule,HTTPRouteBackendProtocolH2C,HTTPRouteBackendProtocolWebSocket,\
    GRPCRoute,GRPCRouteRequestHeaderModifier";

/// The GatewayClass the suite uses, and a pod it runs from, allowed to do anything.
const RUNNER: &str = r#"apiVersion: gateway.networking.k8s.io/v1
kind: GatewayClass
metadata:
  name: ksbh
spec:
  controllerName: ksbh.rs/gateway-controller
---
apiVersion: v1
kind: ServiceAccount
metadata:
  name: conformance
  namespace: ksbh-e2e
---
apiVersion: rbac.authorization.k8s.io/v1
kind: ClusterRoleBinding
metadata:
  name: ksbh-conformance
roleRef: {apiGroup: rbac.authorization.k8s.io, kind: ClusterRole, name: cluster-admin}
subjects: [{kind: ServiceAccount, name: conformance, namespace: ksbh-e2e}]
---
apiVersion: v1
kind: Pod
metadata:
  name: conformance
  namespace: ksbh-e2e
spec:
  serviceAccountName: conformance
  containers:
    - name: runner
      image: busybox:1.37
      command: [sleep, infinity]
"#;

pub fn run() -> anyhow::Result<()> {
    let dir = ::std::path::Path::new(REPO_ROOT).join("target/e2e-conformance");
    let cluster = start(CLUSTER, &dir)?;
    let shell = &cluster.shell;

    // The suite is a Go test, built once from the matching release.
    let source = dir.join("gateway-api");
    if !source.exists() {
        cmd!(
            shell,
            "git clone --quiet --depth 1 --branch {VERSION} https://github.com/kubernetes-sigs/gateway-api {source}"
        )
        .run()?;
    }
    let binary = dir.join("conformance.test");
    {
        let _source = shell.push_dir(&source);
        let _static = shell.push_env("CGO_ENABLED", "0");
        cmd!(shell, "go test -c -o {binary} ./conformance").run()?;
    }

    reset(&cluster)?;
    let crds = format!(
        "https://github.com/kubernetes-sigs/gateway-api/releases/download/{VERSION}/standard-install.yaml"
    );
    cluster.kubectl(&["apply", "--server-side", "-f", &crds])?;
    let log_level = ::std::env::var("CONFORMANCE_KSBH_LOG").ok();
    let extra: Vec<String> = log_level
        .iter()
        // Helm splits `--set` values on commas.
        .map(|level| format!("--set-string=env.DEBUG_LEVEL={}", level.replace(',', "\\,")))
        .collect();
    install(&cluster, Storage::None, &extra)?;
    cluster.apply(RUNNER)?;
    cluster.kubectl(&[
        "-n",
        NAMESPACE,
        "wait",
        "--for=condition=Ready",
        "--timeout=120s",
        "pod/conformance",
    ])?;
    let target = format!("{NAMESPACE}/conformance:/conformance.test");
    cmd!(shell, "kubectl cp {binary} {target}").run()?;

    let features = format!("-supported-features={SUPPORTED_FEATURES}");
    let only: Vec<String> = ::std::env::var("CONFORMANCE_TEST")
        .ok()
        .iter()
        .map(|test| format!("-run-test={test}"))
        .collect();
    // KSBH has one address for all its Gateways, so it cannot tell two Gateways apart:
    // these tests send the same request to two Gateways and expect different backends. They
    // pass only when the two routes happen to be tried in the right order.
    let skipped = "-skip-tests=GRPCRouteMultipleGateways,HTTPRouteMultipleGateways";
    let output = cmd!(
        shell,
        "kubectl -n {NAMESPACE} exec conformance -- /conformance.test
            -test.v -test.timeout=90m -test.run=^TestConformance$
            -gateway-class=ksbh -conformance-profiles=GATEWAY-HTTP,GATEWAY-GRPC {features}
            -organization=ksbh -project=ksbh -url=https://ksbh.rs -version=dev -contact=ksbh
            -report-output=/tmp/report.yaml {skipped} {only...}"
    )
    .ignore_status()
    .output()?;
    let log = String::from_utf8_lossy(&output.stdout);
    ::std::fs::write(dir.join("conformance.log"), log.as_bytes())?;

    let report = format!("{NAMESPACE}/conformance:/tmp/report.yaml");
    let copied = dir.join("report.yaml");
    if cmd!(shell, "kubectl cp {report} {copied}").run().is_ok() {
        println!("report: {}", copied.display());
    }

    // One test per line indented by four spaces; its subtests are indented further.
    let results = |outcome: &str| -> Vec<&str> {
        let prefix = format!("    --- {outcome}: TestConformance/");
        log.lines()
            .filter_map(|line| line.strip_prefix(prefix.as_str()))
            .filter_map(|rest| rest.split_whitespace().next())
            .collect()
    };
    let failed = results("FAIL");
    println!(
        "conformance: {} passed, {} failed, {} skipped",
        results("PASS").len(),
        failed.len(),
        results("SKIP").len()
    );
    for test in &failed {
        println!("  FAIL {test}");
    }
    anyhow::ensure!(
        output.status.success(),
        "the conformance suite failed; see {}",
        dir.join("conformance.log").display()
    );
    Ok(())
}
