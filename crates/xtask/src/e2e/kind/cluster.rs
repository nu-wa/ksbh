//! `kubectl` against the test cluster, and requests to KSBH through a port-forward.

use ::std::{
    net::TcpStream,
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};

use xshell::{Shell, cmd};

use super::NAMESPACE;

const HTTP_PORT: u16 = 22320;
const HTTPS_PORT: u16 = 22321;

pub struct Cluster {
    pub shell: Shell,
    pub kubeconfig: ::std::path::PathBuf,
    forward: Option<Child>,
}

impl Drop for Cluster {
    fn drop(&mut self) {
        if let Some(mut child) = self.forward.take() {
            #[expect(
                clippy::let_underscore_must_use,
                reason = "best-effort cleanup in Drop"
            )]
            let _ = child.kill();
            #[expect(
                clippy::let_underscore_must_use,
                reason = "best-effort cleanup in Drop"
            )]
            let _ = child.wait();
        }
    }
}

impl Cluster {
    pub fn new(shell: Shell, kubeconfig: ::std::path::PathBuf) -> Self {
        Self {
            shell,
            kubeconfig,
            forward: None,
        }
    }

    pub fn apply(&self, manifest: &str) -> anyhow::Result<()> {
        cmd!(self.shell, "kubectl apply -f -")
            .stdin(manifest)
            .quiet()
            .ignore_stdout()
            .run()?;
        Ok(())
    }

    pub fn kubectl(&self, args: &[&str]) -> anyhow::Result<String> {
        Ok(cmd!(self.shell, "kubectl {args...}").quiet().read()?)
    }

    /// (Re)opens the port-forward to the KSBH Deployment. A forward dies with its pod.
    pub fn connect(&mut self) -> anyhow::Result<()> {
        if let Some(mut child) = self.forward.take() {
            child.kill()?;
            child.wait()?;
        }
        let child = Command::new("kubectl")
            .env("KUBECONFIG", &self.kubeconfig)
            .args(["-n", NAMESPACE, "port-forward", "deployment/ksbh"])
            .args([format!("{HTTP_PORT}:8080"), format!("{HTTPS_PORT}:8081")])
            .stdout(Stdio::null())
            .spawn()?;
        self.forward = Some(child);

        let deadline = Instant::now() + Duration::from_secs(30);
        while TcpStream::connect(("127.0.0.1", HTTP_PORT)).is_err() {
            anyhow::ensure!(Instant::now() < deadline, "port-forward did not open");
            ::std::thread::sleep(Duration::from_millis(200));
        }
        Ok(())
    }

    /// Polls until `GET http://{host}{path}` answers `status` with `body` in the response.
    /// Configuration reaches KSBH through watches, so every check has to wait for it.
    pub fn expect_http(
        &self,
        host: &str,
        path: &str,
        status: u16,
        body: &str,
    ) -> anyhow::Result<()> {
        let header = format!("Host: {host}");
        let format = "\n%{http_code}";
        let url = format!("http://127.0.0.1:{HTTP_PORT}{path}");
        let deadline = Instant::now() + Duration::from_secs(90);
        loop {
            let output = cmd!(
                self.shell,
                "curl -s --max-time 5 -H {header} -w {format} {url}"
            )
            .quiet()
            .ignore_status()
            .read()?;
            let (got_body, got_status) = output.rsplit_once('\n').unwrap_or(("", &output));
            if got_status == status.to_string() && got_body.contains(body) {
                return Ok(());
            }
            anyhow::ensure!(
                Instant::now() < deadline,
                "{host}{path}: wanted {status} containing {body:?}, last got {got_status}: {got_body}"
            );
            ::std::thread::sleep(Duration::from_millis(500));
        }
    }

    /// Polls until KSBH serves `host` over TLS with a certificate that `ca` verifies.
    pub fn expect_https(
        &self,
        host: &str,
        ca: &::std::path::Path,
        body: &str,
    ) -> anyhow::Result<()> {
        let resolve = format!("{host}:{HTTPS_PORT}:127.0.0.1");
        let url = format!("https://{host}:{HTTPS_PORT}/");
        let deadline = Instant::now() + Duration::from_secs(90);
        loop {
            let output = cmd!(
                self.shell,
                "curl -sS --max-time 5 --cacert {ca} --resolve {resolve} {url}"
            )
            .quiet()
            .ignore_status()
            .output()?;
            let got = String::from_utf8_lossy(&output.stdout);
            if output.status.success() && got.contains(body) {
                return Ok(());
            }
            anyhow::ensure!(
                Instant::now() < deadline,
                "https://{host}: wanted {body:?} under {}, last got {got}{}",
                ca.display(),
                String::from_utf8_lossy(&output.stderr)
            );
            ::std::thread::sleep(Duration::from_millis(500));
        }
    }
}
