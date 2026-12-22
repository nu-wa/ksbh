//! One KSBH process with its own directory, plus a backend for it to proxy to.

use ::std::{
    path::PathBuf,
    process::{Child, Command, Stdio},
    sync::Arc,
    time::Duration,
};

use serde_json::{Value, json};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    sync::Mutex,
    task::JoinHandle,
};

use crate::REPO_ROOT;

/// A port for this drill. Drills that run at the same time get different slots, so their ports
/// do not collide.
pub fn port(number: u16) -> u16 {
    let slot = ::std::env::var("KSBH_DRILL_SLOT")
        .ok()
        .and_then(|slot| slot.parse::<u16>().ok())
        .unwrap_or(0);
    22400 + slot * 20 + number
}

pub struct Env {
    pub dir: PathBuf,
    /// Everything the backend has read, as raw bytes.
    pub received: Arc<Mutex<Vec<u8>>>,
    pub grace_seconds: u64,
    /// Extra environment variables for KSBH.
    pub vars: Vec<(&'static str, String)>,
    ksbh: Option<Child>,
    backend: JoinHandle<()>,
}

impl Env {
    /// Prepares an empty directory and starts the backend. KSBH starts with [`Env::start`], so a
    /// drill can write certificates or secret files first.
    pub async fn new(name: &str) -> anyhow::Result<Self> {
        let dir = ::std::path::Path::new(REPO_ROOT)
            .join("target/drill")
            .join(name);
        if dir.exists() {
            ::std::fs::remove_dir_all(&dir)?;
        }
        ::std::fs::create_dir_all(dir.join("static"))?;

        let received = Arc::new(Mutex::new(Vec::new()));
        let record = Arc::clone(&received);
        let listener = TcpListener::bind(("127.0.0.1", port(13))).await?;
        // Answers `backend user=<x-user> path=<path>`. `/slow` takes 6 seconds.
        let backend = tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                let record = Arc::clone(&record);
                tokio::spawn(async move {
                    let mut buffer = [0u8; 8192];
                    while let Ok(read @ 1..) = stream.read(&mut buffer).await {
                        let bytes = buffer.get(..read).unwrap_or_default();
                        {
                            let mut record = record.lock().await;
                            if record.len() < 4 * 1024 * 1024 {
                                record.extend_from_slice(bytes);
                            }
                        }
                        let text = String::from_utf8_lossy(bytes);
                        let path = text.split(' ').nth(1).unwrap_or_default();
                        let user = text
                            .lines()
                            .find_map(|line| {
                                let (name, value) = line.split_once(':')?;
                                name.eq_ignore_ascii_case("x-user").then(|| value.trim())
                            })
                            .unwrap_or_default();
                        if path == "/slow" {
                            tokio::time::sleep(Duration::from_secs(6)).await;
                        }
                        let body = format!("backend user={user} path={path}");
                        let response = format!(
                            "HTTP/1.1 200 OK\r\ncontent-type: text/plain\r\ncontent-length: {}\r\n\r\n{body}",
                            body.len()
                        );
                        if stream.write_all(response.as_bytes()).await.is_err() {
                            break;
                        }
                    }
                });
            }
        });
        Ok(Self {
            dir,
            received,
            grace_seconds: 0,
            vars: Vec::new(),
            ksbh: None,
            backend,
        })
    }

    /// An ingress for `host` that proxies everything to the backend.
    pub fn site(host: &str, modules: &[&str]) -> Value {
        Self::site_on(host, modules, port(13))
    }

    /// Like [`Self::site`], for a backend the drill runs itself on `backend_port`.
    pub fn site_on(host: &str, modules: &[&str], backend_port: u16) -> Value {
        json!({ "name": host, "host": host, "modules": modules, "paths": [{
            "path": "/", "type": "prefix",
            "target": { "service": { "host": "127.0.0.1", "port": backend_port } },
        }]})
    }

    pub async fn start(&mut self, provider: &Value) -> anyhow::Result<()> {
        ::std::fs::write(self.dir.join("provider.yaml"), provider.to_string())?;
        let modules = ::std::path::Path::new(REPO_ROOT).join("target/drill/modules");
        let config = json!({
            "listeners": {
                "http": format!("127.0.0.1:{}", port(10)),
                "https": format!("127.0.0.1:{}", port(11)),
                "metrics": format!("127.0.0.1:{}", port(12)),
            },
            "provider": { "type": "file", "path": self.dir.join("provider.yaml") },
            "static_files": { "path": self.dir.join("static") },
            "modules": { "modules_directory": modules, "callback_path": "/_ksbh/modules/", "data_directory": self.dir.join("data") },
            "server": { "grace_period_seconds": self.grace_seconds },
            "proxy": { "https_redirect": "off" },
            "wasm": { "allowed_capabilities": ["logging", "request-body", "client", "storage", "clock", "outbound-http", "secure-random", "files", "files-write", "database", "database-write"] },
        });
        ::std::fs::write(self.dir.join("ksbh.yaml"), config.to_string())?;

        // A KSBH left over from a killed run would answer in place of the one started here.
        anyhow::ensure!(
            TcpStream::connect(("127.0.0.1", port(10))).await.is_err(),
            "something already listens on port {}",
            port(10)
        );
        let log = ::std::fs::File::options()
            .create(true)
            .append(true)
            .open(self.dir.join("ksbh.log"))?;
        self.ksbh = Some(
            Command::new(::std::env::var("KSBH_DRILL_BINARY")?)
                .current_dir(&self.dir)
                .env("KSBH_CONFIG_FILE", self.dir.join("ksbh.yaml"))
                .envs(self.vars.iter().map(|(name, value)| (name, value)))
                .stdout(Stdio::from(log.try_clone()?))
                .stderr(Stdio::from(log))
                .spawn()?,
        );

        for _ in 0..100 {
            anyhow::ensure!(
                !self.exited()?,
                "ksbh exited at startup, see {}",
                self.dir.join("ksbh.log").display()
            );
            if TcpStream::connect(("127.0.0.1", port(10))).await.is_ok() {
                // Modules load in the background, after the listener is up.
                tokio::time::sleep(Duration::from_millis(1500)).await;
                return Ok(());
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
        anyhow::bail!(
            "ksbh did not start, see {}",
            self.dir.join("ksbh.log").display()
        )
    }

    pub fn pid(&self) -> Option<u32> {
        self.ksbh.as_ref().map(Child::id)
    }

    pub fn exited(&mut self) -> anyhow::Result<bool> {
        match self.ksbh.as_mut() {
            Some(child) => Ok(child.try_wait()?.is_some()),
            None => Ok(true),
        }
    }

    /// Sends twenty more requests that all have to get the same answer. For answers that deny,
    /// where one that gets through matters and [`Self::expect`] would not see it.
    pub async fn holds(&self, host: &str, path: &str, expected: &str) -> anyhow::Result<()> {
        for number in 1..=20 {
            let response = get(host, path, "").await?;
            anyhow::ensure!(
                response.contains(expected),
                "request {number} to {host}{path} answered `{}`, not `{expected}`",
                response.lines().next().unwrap_or("nothing")
            );
        }
        Ok(())
    }

    pub fn stop(&mut self) -> anyhow::Result<()> {
        if let Some(mut child) = self.ksbh.take() {
            child.kill()?;
            child.wait()?;
        }
        Ok(())
    }

    /// Waits up to `seconds` for a GET to contain `expected`. On timeout, the error carries the
    /// last response's status line and body tail.
    pub async fn expect(
        &self,
        seconds: u64,
        host: &str,
        path: &str,
        expected: &str,
    ) -> anyhow::Result<()> {
        let started = tokio::time::Instant::now();
        loop {
            let response = get(host, path, "").await.unwrap_or_default();
            if response.contains(expected) {
                return Ok(());
            }
            if started.elapsed() > Duration::from_secs(seconds) {
                let status = response.lines().next().unwrap_or("no response");
                let body = response.split_once("\r\n\r\n").map_or("", |(_, body)| body);
                let body: String = body.chars().take(120).collect();
                anyhow::bail!(
                    "waited {seconds}s for {host}{path} to answer `{expected}`, it answers `{status}` {body}"
                );
            }
            tokio::time::sleep(Duration::from_millis(300)).await;
        }
    }
}

/// The whole response to one GET over plain HTTP, status line first. `headers` is zero or more
/// complete header lines.
pub async fn get(host: &str, path: &str, headers: &str) -> anyhow::Result<String> {
    let mut stream = TcpStream::connect(("127.0.0.1", port(10))).await?;
    let request =
        format!("GET {path} HTTP/1.1\r\nhost: {host}\r\n{headers}connection: close\r\n\r\n");
    stream.write_all(request.as_bytes()).await?;
    let mut response = Vec::new();
    let mut chunk = [0u8; 4096];
    loop {
        // A module may take seconds to answer. Once bytes are flowing, a pause means the end.
        let patience = if response.is_empty() { 20_000 } else { 1500 };
        let Ok(Ok(read @ 1..)) =
            tokio::time::timeout(Duration::from_millis(patience), stream.read(&mut chunk)).await
        else {
            break;
        };
        response.extend_from_slice(chunk.get(..read).unwrap_or_default());
        let text = String::from_utf8_lossy(&response);
        if let Some((head, body)) = text.split_once("\r\n\r\n") {
            let length = head.lines().find_map(|line| {
                let (name, value) = line.split_once(':')?;
                name.eq_ignore_ascii_case("content-length")
                    .then(|| value.trim().parse::<usize>().ok())?
            });
            if length.is_some_and(|length| body.len() >= length) {
                break;
            }
        }
    }
    Ok(String::from_utf8_lossy(&response).into_owned())
}

impl Drop for Env {
    fn drop(&mut self) {
        self.backend.abort();
        if let Err(error) = self.stop() {
            eprintln!("failed to stop ksbh after a drill: {error}");
        }
    }
}
