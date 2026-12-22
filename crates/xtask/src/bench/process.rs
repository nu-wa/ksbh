use ::std::{
    path::Path,
    process::{Child, Command, Stdio},
    time::Duration,
};

use serde_json::json;
use xshell::{Shell, cmd};

use crate::REPO_ROOT;

use super::scenario::Scenario;

/// Below the range Linux hands out as source ports (32768 and up): a port in that range can be
/// taken by one of the benchmark's own outgoing connections and ksbh could not bind it.
pub const HTTP: u16 = 24440;
pub const HTTPS: u16 = 24441;

/// A running ksbh process. The process is killed when this value is dropped.
pub struct Ksbh {
    pub(super) child: Child,
}

impl Drop for Ksbh {
    fn drop(&mut self) {
        if let Err(error) = self.child.kill().and_then(|()| self.child.wait()) {
            eprintln!("failed to stop ksbh after a benchmark: {error}");
        }
    }
}

/// Writes the scenario's configuration into `dir` and starts ksbh with it, on `cpus` if given.
pub async fn start(
    binary: &Path,
    dir: &Path,
    scenario: &Scenario,
    upstream_port: u16,
    cpus: Option<&str>,
) -> anyhow::Result<Ksbh> {
    let shell = Shell::new()?;
    shell.change_dir(dir);
    cmd!(shell, "openssl req -x509 -newkey ec -pkeyopt ec_paramgen_curve:prime256v1 -nodes -days 1 -subj /CN=bench.test -addext subjectAltName=DNS:bench.test,DNS:sso.test,DNS:challenge.test,DNS:nobody.test,DNS:down.test,DNS:broken.test -keyout bench.key -out bench.crt")
        .quiet()
        .ignore_stderr()
        .run()?;

    let provider = scenario
        .provider
        .as_ref()
        .map(ToString::to_string)
        .unwrap_or_default()
        .replace("\"UPSTREAM\"", &upstream_port.to_string())
        .replace("\"CERT\"", "\"bench.crt\"")
        .replace("\"KEY\"", "\"bench.key\"");
    ::std::fs::write(dir.join("provider.yaml"), provider)?;
    ::std::fs::create_dir_all(dir.join("static"))?;
    let mut config = json!({
        "listeners": {
            "http": format!("127.0.0.1:{HTTP}"),
            "https": format!("127.0.0.1:{HTTPS}"),
            "metrics": "127.0.0.1:24442",
        },
        "provider": { "type": "file", "path": dir.join("provider.yaml") },
        "static_files": { "path": dir.join("static") },
        "modules": {
            "modules_directory": Path::new(REPO_ROOT).join("target/bench/modules"),
            "callback_path": "/_ksbh/modules/",
        },
        "wasm": {
            "outbound_http_timeout": "10s",
            "allowed_capabilities": [
                "logging", "client", "storage", "clock", "secure-random", "outbound-http",
            ],
        },
    });
    // Scenarios with many clients name them in X-Forwarded-For, which only counts from a trusted
    // peer. Plain HTTP is not redirected unless the scenario is about the redirect.
    let mut proxy = json!({ "https_redirect": if scenario.https_redirect { "on" } else { "off" } });
    if (scenario.addresses || scenario.script != "get.js")
        && let Some(object) = proxy.as_object_mut()
    {
        object.insert("trusted_proxies".to_string(), json!(["127.0.0.0/8"]));
    }
    if let Some(object) = config.as_object_mut() {
        object.insert("proxy".to_string(), proxy);
    }
    ::std::fs::write(dir.join("ksbh.yaml"), config.to_string())?;

    let log = ::std::fs::File::create(dir.join("ksbh.log"))?;
    let mut command = match cpus {
        Some(cpus) => {
            let mut command = Command::new("taskset");
            command.args(["-c", cpus]).arg(binary);
            command
        }
        None => Command::new(binary),
    };
    if scenario.dex {
        command.env("SSL_CERT_FILE", dir.join("ca.crt"));
    }
    let child = command
        .current_dir(dir)
        .env("KSBH_CONFIG_FILE", dir.join("ksbh.yaml"))
        .env("DEBUG_LEVEL", &scenario.log)
        .stdin(Stdio::null())
        .stdout(Stdio::from(log.try_clone()?))
        .stderr(Stdio::from(log))
        .spawn()?;
    let ksbh = Ksbh { child };

    for _ in 0..150 {
        // Ready means the modules have compiled, which happens after the listener is up.
        let ready = reqwest::get("http://127.0.0.1:24442/readyz").await;
        if ready.is_ok_and(|response| response.status().is_success()) {
            tokio::time::sleep(Duration::from_secs(1)).await;
            return Ok(ksbh);
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    anyhow::bail!("ksbh did not start, see {}", dir.join("ksbh.log").display())
}
