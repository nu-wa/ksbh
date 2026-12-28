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

/// A request to KSBH through the port-forward.
#[derive(Default)]
pub struct Request<'a> {
    pub host: &'a str,
    pub path: &'a str,
    /// GET when left out.
    pub method: Option<&'a str>,
    /// Extra headers, as `Name: value`.
    pub headers: &'a [&'a str],
}

/// What KSBH answered: the status, the status line and headers, and the body.
pub struct Response {
    pub status: u16,
    pub head: String,
    pub body: String,
}

pub struct Cluster {
    pub shell: Shell,
    pub kubeconfig: ::std::path::PathBuf,
    forward: Option<Child>,
}

impl Response {
    /// The first value of the header `name`.
    pub fn header(&self, name: &str) -> Option<&str> {
        self.head.lines().skip(1).find_map(|line| {
            let (found, value) = line.split_once(':')?;
            found.eq_ignore_ascii_case(name).then(|| value.trim())
        })
    }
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

    /// Sends one request over plain HTTP. A request that gets no answer has status 0.
    pub fn send(&self, request: &Request<'_>) -> anyhow::Result<Response> {
        let mut args = vec![
            "-s".to_string(),
            "--max-time".to_string(),
            "5".to_string(),
            "-D".to_string(),
            "-".to_string(),
            "-H".to_string(),
            format!("Host: {}", request.host),
        ];
        if let Some(method) = request.method {
            args.extend(["-X".to_string(), method.to_string()]);
        }
        for header in request.headers {
            args.extend(["-H".to_string(), (*header).to_string()]);
        }
        args.push(format!("http://127.0.0.1:{HTTP_PORT}{}", request.path));

        let output = cmd!(self.shell, "curl {args...}")
            .quiet()
            .ignore_status()
            .read()?;
        let (head, body) = output.split_once("\r\n\r\n").unwrap_or((&output, ""));
        let status = head
            .split_whitespace()
            .nth(1)
            .and_then(|status| status.parse().ok())
            .unwrap_or(0);
        Ok(Response {
            status,
            head: head.to_string(),
            body: body.to_string(),
        })
    }

    /// Polls until the answer to `request` passes `check`, which says what it
    /// wants. Configuration reaches KSBH through watches, so every check has to
    /// wait for it.
    pub fn expect(
        &self,
        request: &Request<'_>,
        wanted: &str,
        check: impl Fn(&Response) -> bool,
    ) -> anyhow::Result<()> {
        let deadline = Instant::now() + Duration::from_secs(90);
        loop {
            let response = self.send(request)?;
            if check(&response) {
                return Ok(());
            }
            anyhow::ensure!(
                Instant::now() < deadline,
                "{}{}: wanted {wanted}, last got {}: {}{}",
                request.host,
                request.path,
                response.status,
                response.head,
                response.body
            );
            ::std::thread::sleep(Duration::from_millis(500));
        }
    }

    /// Sends `request` `count` times; every answer must pass `check`. For what
    /// must never happen, once the configuration is in place.
    pub fn expect_every(
        &self,
        request: &Request<'_>,
        count: usize,
        wanted: &str,
        check: impl Fn(&Response) -> bool,
    ) -> anyhow::Result<()> {
        for _ in 0..count {
            let response = self.send(request)?;
            anyhow::ensure!(
                check(&response),
                "{}{}: wanted every answer {wanted}, got {}: {}",
                request.host,
                request.path,
                response.status,
                response.body
            );
        }
        Ok(())
    }

    /// Polls until `GET http://{host}{path}` answers `status` with `body` in the response.
    pub fn expect_http(
        &self,
        host: &str,
        path: &str,
        status: u16,
        body: &str,
    ) -> anyhow::Result<()> {
        let request = Request {
            host,
            path,
            ..Request::default()
        };
        self.expect(
            &request,
            &format!("{status} containing {body:?}"),
            |response| response.status == status && response.body.contains(body),
        )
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
