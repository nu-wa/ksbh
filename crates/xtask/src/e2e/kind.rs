//! End-to-end tests against the Helm chart and the release image, in a kind cluster.
//!
//! Every `kubectl` and `helm` call uses a kubeconfig file under `target/`, so the lane cannot
//! reach the cluster that the user's own kubeconfig points at.

mod cluster;
pub mod conformance;
mod gateway;
mod tests;

use xshell::{Shell, cmd};

use super::{Storage, network::job_container};
use crate::{REPO_ROOT, chart::CHART_DIR};

use cluster::Cluster;

const CLUSTER: &str = "ksbh-e2e";
const NAMESPACE: &str = "ksbh-e2e";
const APPS: &str = "ksbh-e2e-apps";
const IMAGE: &str = "ksbh:e2e";
/// The Gateway API CRDs, standard channel, at the version the `gateway-api` crate targets.
const GATEWAY_API_CRDS: &str =
    "https://github.com/kubernetes-sigs/gateway-api/releases/download/v1.7.0/standard-install.yaml";

const POSTGRES: &str = r#"apiVersion: apps/v1
kind: Deployment
metadata:
  name: postgres
  namespace: ksbh-e2e
spec:
  selector:
    matchLabels: {app: postgres}
  template:
    metadata:
      labels: {app: postgres}
    spec:
      containers:
        - name: postgres
          image: postgres:17-alpine
          env:
            - {name: POSTGRES_PASSWORD, value: e2e}
          readinessProbe:
            exec:
              command: [pg_isready, -h, 127.0.0.1, -U, postgres]
---
apiVersion: v1
kind: Service
metadata:
  name: postgres
  namespace: ksbh-e2e
spec:
  selector: {app: postgres}
  ports:
    - port: 5432
"#;

/// Creates the kind cluster `name`, or reuses it, with the release image loaded.
/// Its kubeconfig and the lane's files go under `dir`.
fn start(name: &str, dir: &::std::path::Path) -> anyhow::Result<Cluster> {
    let shell = Shell::new()?;
    shell.change_dir(REPO_ROOT);

    ::std::fs::create_dir_all(dir)?;
    let kubeconfig = dir.join("kubeconfig");
    shell.set_var("KUBECONFIG", &kubeconfig);

    let clusters = cmd!(shell, "kind get clusters").read()?;
    if clusters.lines().any(|line| line == name) {
        cmd!(shell, "kind export kubeconfig --name {name}").run()?;
    } else {
        cmd!(shell, "kind create cluster --name {name}").run()?;
    }
    if let Some(id) = job_container()? {
        // The API server is published on the loopback address of Docker's host. From a container
        // it is reached over kind's own network.
        let joined = r#"{{if index .NetworkSettings.Networks "kind"}}joined{{end}}"#;
        let joined = cmd!(shell, "docker inspect {id} --format {joined}").read()?;
        if joined.is_empty() {
            cmd!(shell, "docker network connect kind {id}").run()?;
        }
        cmd!(shell, "kind export kubeconfig --internal --name {name}").run()?;
    }
    // CI builds the image once, for this lane and for the ones that run its binary.
    if let Some(image) = ::std::env::var_os("KSBH_IMAGE") {
        cmd!(shell, "docker tag {image} {IMAGE}").run()?;
    } else {
        cmd!(
            shell,
            "docker build -f docker/build/release.Dockerfile -t {IMAGE} ."
        )
        .run()?;
    }
    cmd!(shell, "kind load docker-image {IMAGE} --name {name}").run()?;
    Ok(Cluster::new(shell, kubeconfig))
}

pub fn run(storage: Storage) -> anyhow::Result<()> {
    let dir = ::std::path::Path::new(REPO_ROOT).join("target/e2e-kind");
    let mut cluster = start(CLUSTER, &dir)?;
    reset(&cluster)?;
    // Installed before KSBH, so that it handles the Gateway API from its first sync.
    cluster.kubectl(&["apply", "--server-side", "-f", GATEWAY_API_CRDS])?;
    install(&cluster, storage, &[])?;
    cluster.connect()?;

    println!("e2e kind, storage: {storage:?}");
    let result = tests::routing(&cluster)
        .and_then(|()| tests::certificates(&cluster, &dir))
        .and_then(|()| tests::modules(&cluster))
        .and_then(|()| gateway::gateway_api(&cluster, &dir))
        .and_then(|()| tests::restart(&mut cluster))
        .and_then(|()| tests::system_ca(&mut cluster, &dir))
        .and_then(|()| tests::https_redirect(&mut cluster))
        .and_then(|()| {
            if !matches!(storage, Storage::Postgres) {
                return Ok(());
            }
            // Everything above also passes if KSBH only ever uses memory. It creates its table
            // on every connection it opens.
            let table = cluster.kubectl(&[
                "-n",
                NAMESPACE,
                "exec",
                "deployment/postgres",
                "--",
                "psql",
                "-U",
                "postgres",
                "-tAc",
                "SELECT to_regclass('ksbh_storage') IS NOT NULL",
            ])?;
            anyhow::ensure!(table.trim() == "t", "KSBH never connected to Postgres");
            Ok(())
        });

    if result.is_err() {
        // The cluster is left as it is for inspection; this is the usual first question.
        println!(
            "{}",
            cluster.kubectl(&["-n", NAMESPACE, "logs", "deployment/ksbh", "--tail=60"])?
        );
    }
    result
}

/// Removes what a previous run or the other storage mode left behind.
fn reset(cluster: &Cluster) -> anyhow::Result<()> {
    let shell = &cluster.shell;
    cmd!(
        shell,
        "helm uninstall ksbh -n {NAMESPACE} --ignore-not-found --wait"
    )
    .run()?;
    cluster.kubectl(&[
        "delete",
        "namespace",
        NAMESPACE,
        APPS,
        gateway::TEAM,
        "--ignore-not-found",
        "--wait",
    ])?;
    let crd = cluster.kubectl(&[
        "get",
        "crd",
        "moduleconfigurations.modules.ksbh.rs",
        "--ignore-not-found",
        "-o",
        "name",
    ])?;
    if !crd.is_empty() {
        cluster.kubectl(&["delete", "moduleconfigurations", "--all"])?;
    }
    cluster.kubectl(&["create", "namespace", NAMESPACE])?;
    cluster.kubectl(&["create", "namespace", APPS])?;
    Ok(())
}

/// Installs the chart with the lane's values, then `extra` `--set` flags.
fn install(cluster: &Cluster, storage: Storage, extra: &[String]) -> anyhow::Result<()> {
    let mut sets = vec![
        "--set=image.repository=ksbh",
        "--set=image.tag=e2e",
        "--set=image.pullPolicy=IfNotPresent",
        "--set=persistence.enabled=false",
        "--set=service.type=ClusterIP",
        // The tests talk plain HTTP, and the redirect is on by default.
        "--set=app.proxy.httpsRedirect=off",
    ];
    if matches!(storage, Storage::Postgres) {
        cluster.apply(POSTGRES)?;
        cluster.kubectl(&[
            "-n",
            NAMESPACE,
            "rollout",
            "status",
            "deployment/postgres",
            "--timeout=180s",
        ])?;
        sets.push("--set=app.postgresUrl=postgres://postgres:e2e@postgres:5432/postgres");
    }
    let shell = &cluster.shell;
    cmd!(
        shell,
        "helm upgrade --install ksbh {CHART_DIR} -n {NAMESPACE} --wait --timeout 180s {sets...} {extra...}"
    )
    .run()?;

    if matches!(storage, Storage::Postgres) {
        let env = cluster.kubectl(&["-n", NAMESPACE, "get", "deployment", "ksbh", "-o",
            "jsonpath={.spec.template.spec.containers[0].env[?(@.name==\"KSBH__STORAGE__POSTGRES_URL\")]}"])?;
        anyhow::ensure!(
            env.contains("secretKeyRef") && !env.contains("postgres://"),
            "the Postgres URL is not read from a Secret: {env}"
        );
        println!("  ok  the Postgres URL reaches the pod through a Secret");
    }
    Ok(())
}
