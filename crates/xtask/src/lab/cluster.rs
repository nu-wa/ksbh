//! Creating and deleting the lab cluster, and `kubectl` against it.

use xshell::cmd;

use crate::{REPO_ROOT, chart::CHART_DIR};

use super::{CLUSTER, Lab};

const MANIFESTS: &[&str] = &[
    "postgres", "httpbin", "forgejo", "registry", "garage", "webdav", "grpcbin", "dex",
];

impl Lab {
    pub(super) fn up(&self) -> anyhow::Result<()> {
        let shell = &self.shell;
        let node = format!("{CLUSTER}-control-plane");
        let clusters = cmd!(shell, "kind get clusters").read()?;
        if clusters.lines().any(|line| line == CLUSTER) {
            cmd!(shell, "docker start {node}").run()?;
            cmd!(shell, "kind export kubeconfig --name {CLUSTER}").run()?;
        } else {
            let config = format!("{}/lab/kind.yaml", env!("CARGO_MANIFEST_DIR"));
            cmd!(shell, "kind create cluster --config {config} --wait 120s").run()?;
        }
        // The whole cluster lives in this one container, so this bounds the lab.
        cmd!(shell, "docker update --memory 6g --memory-swap 6g {node}").run()?;

        cmd!(
            shell,
            "docker build -f docker/build/release.Dockerfile -t ksbh:lab {REPO_ROOT}"
        )
        .run()?;
        cmd!(shell, "kind load docker-image ksbh:lab --name {CLUSTER}").run()?;

        for namespace in ["lab", "ksbh-lab"] {
            let yaml = cmd!(
                shell,
                "kubectl create namespace {namespace} --dry-run=client -o yaml"
            )
            .read()?;
            cmd!(shell, "kubectl apply -f -").stdin(yaml).run()?;
        }

        let ca = self.dir.join("ca.crt");
        let ca_key = self.dir.join("ca.key");
        if !ca.exists() {
            cmd!(shell, "openssl req -x509 -newkey ec -pkeyopt ec_paramgen_curve:prime256v1 -nodes -days 3650 -subj /CN=ksbh-lab-ca -addext basicConstraints=critical,CA:TRUE -keyout {ca_key} -out {ca}").run()?;
        }
        self.issue_certificate()?;

        // KSBH talks to Dex over TLS and has to trust the lab CA.
        let yaml = cmd!(
            shell,
            "kubectl -n ksbh-lab create configmap lab-ca --from-file=ca.crt={ca} --dry-run=client -o yaml"
        )
        .read()?;
        cmd!(shell, "kubectl apply -f -").stdin(yaml).run()?;
        let crd = format!("{CHART_DIR}/crds");
        cmd!(
            shell,
            "kubectl apply --server-side --force-conflicts -f {crd}"
        )
        .run()?;
        cmd!(
            shell,
            "kubectl wait --for=condition=Established crd/moduleconfigurations.modules.ksbh.rs"
        )
        .run()?;

        for name in MANIFESTS {
            let path = format!("{}/lab/{name}.yaml", env!("CARGO_MANIFEST_DIR"));
            cmd!(shell, "kubectl apply -f {path}").run()?;
        }

        let https = super::HTTPS_PORT.to_string();
        let capabilities = "{logging,client,storage,clock,outbound-http,secure-random}";
        cmd!(
            shell,
            "helm upgrade --install ksbh {CHART_DIR} -n ksbh-lab --wait --timeout 240s
                --set=image.repository=ksbh --set=image.tag=lab --set=image.pullPolicy=Never
                --set=persistence.enabled=false
                --set=service.type=NodePort
                --set=service.nodePorts.http=30080 --set=service.nodePorts.https=30443
                --set=app.wasm.allowedCapabilities={capabilities}
                --set=app.proxy.httpsRedirectPort={https}
                --set=app.postgresUrl=postgres://postgres:lab@postgres.lab:5432/postgres
                --set=env.DEBUG_LEVEL=info
                --set=configEnv.SSL_CERT_FILE=/lab-ca/ca.crt
                --set=volumes[0].name=lab-ca --set=volumes[0].configMap.name=lab-ca
                --set=volumeMounts[0].name=lab-ca --set=volumeMounts[0].mountPath=/lab-ca"
        )
        .run()?;
        // The issuer's hostname has to lead to Dex from inside the KSBH pod too.
        let address = "jsonpath={.spec.clusterIP}";
        let dex = cmd!(shell, "kubectl -n lab get service dex -o {address}").read()?;
        let patch = format!(
            r#"{{"spec":{{"template":{{"spec":{{"hostAliases":[{{"ip":"{dex}","hostnames":["dex.lab.localhost"]}}]}}}}}}}}"#
        );
        cmd!(
            shell,
            "kubectl -n ksbh-lab patch deployment ksbh -p {patch}"
        )
        .run()?;
        // The image tag never changes, so a rebuilt image needs a new pod.
        cmd!(shell, "kubectl -n ksbh-lab rollout restart deployment/ksbh").run()?;
        cmd!(
            shell,
            "kubectl -n ksbh-lab rollout status deployment/ksbh --timeout=240s"
        )
        .run()?;
        for name in MANIFESTS {
            cmd!(
                shell,
                "kubectl -n lab rollout status deployment/{name} --timeout=300s"
            )
            .run()?;
        }

        println!("\nThe lab is up. Run the checks with: cargo xtask lab test");
        println!("In a browser: https://httpbin.lab.localhost:{https}/");
        println!("CA certificate: {}", ca.display());
        Ok(())
    }

    pub(super) fn down(&self) -> anyhow::Result<()> {
        cmd!(self.shell, "kind delete cluster --name {CLUSTER}").run()?;
        Ok(())
    }

    /// Writes a new certificate for every lab host, signed by the lab CA, into the Secret the
    /// Ingresses use.
    pub(super) fn issue_certificate(&self) -> anyhow::Result<()> {
        let shell = &self.shell;
        let (ca, ca_key) = (self.dir.join("ca.crt"), self.dir.join("ca.key"));
        let (cert, key) = (self.dir.join("tls.crt"), self.dir.join("tls.key"));
        cmd!(shell, "openssl req -x509 -newkey ec -pkeyopt ec_paramgen_curve:prime256v1 -nodes -days 365 -subj /CN=lab.localhost -addext subjectAltName=DNS:*.lab.localhost -addext basicConstraints=critical,CA:FALSE -CA {ca} -CAkey {ca_key} -keyout {key} -out {cert}")
            .quiet()
            .ignore_stderr()
            .run()?;
        let yaml = cmd!(
            shell,
            "kubectl -n lab create secret tls lab-tls --cert={cert} --key={key} --dry-run=client -o yaml"
        )
        .quiet()
        .read()?;
        cmd!(shell, "kubectl apply -f -")
            .stdin(yaml)
            .quiet()
            .run()?;
        Ok(())
    }
}
