//! End-to-end tests against the real `ksbh` binary and the real module components.
//!
//! KSBH trusts the loopback peer here, so a test picks its client address with `X-Forwarded-For`.
//! Counters are per address and network, so every test uses its own address range.

mod attacks;
pub mod authentik;
pub mod client;
mod error_pages;
mod hardening;
mod not_found;
pub mod oidc;
mod paths;
mod proof_of_work;
mod unavailable;

use ::std::{
    process::{Child, Command, Stdio},
    time::Duration,
};

use xshell::Shell;

use super::{Storage, postgres};
use crate::{REPO_ROOT, bench::guests};

use client::Client;

const PORT: u16 = 22310;
const UPSTREAM_PORT: u16 = 22306;

/// Kills ksbh when a test fails or the run ends.
struct Ksbh(Child);

impl Drop for Ksbh {
    fn drop(&mut self) {
        #[expect(
            clippy::let_underscore_must_use,
            reason = "best-effort cleanup in Drop"
        )]
        let _ = self.0.kill();
        #[expect(
            clippy::let_underscore_must_use,
            reason = "best-effort cleanup in Drop"
        )]
        let _ = self.0.wait();
    }
}

pub async fn run(storage: Storage) -> anyhow::Result<()> {
    let shell = Shell::new()?;
    shell.change_dir(REPO_ROOT);
    let binary = crate::build::test_binary()?;

    let dir = ::std::path::Path::new(REPO_ROOT).join("target/e2e");
    let modules_dir = dir.join("modules");
    guests::prepare(&modules_dir)?;

    let _dex = oidc::start(&dir, &format!("http://{}{}", oidc::HOST, oidc::CALLBACK)).await?;
    let database = match storage {
        Storage::Postgres => Some(postgres::start().await?),
        Storage::None => None,
    };

    let module = |name: &str, kind: &str, capabilities: &[&str], config: serde_json::Value| serde_json::json!({ "name": name, "type": kind, "weight": 0, "capabilities": capabilities, "config": config });
    let ingress = |host: &str, module: &str| {
        serde_json::json!({ "name": host, "host": host, "modules": [module], "paths": [{
            "path": "/", "type": "prefix",
            "target": { "service": { "host": "127.0.0.1", "port": UPSTREAM_PORT } },
        }]})
    };
    let at = |name: &str, host: &str, path: &str, modules: &[&str]| {
        serde_json::json!({ "name": name, "host": host, "modules": modules, "paths": [{
            "path": path, "type": "prefix",
            "target": { "service": { "host": "127.0.0.1", "port": UPSTREAM_PORT } },
        }]})
    };
    let provider = serde_json::json!({
        "certificates": [],
        "modules": [
            module("limit", "rate-limit", &["client", "logging"], serde_json::json!({})),
            module("limit-high", "rate-limit", &["client", "logging"], serde_json::json!({
                "limit": { "literal": "1500" },
            })),
            module("scan", "scanner", &["client", "logging"], serde_json::json!({})),
            module("pow", "proof-of-work", &["storage", "client", "clock", "logging"], serde_json::json!({
                "secret": { "literal": "0123456789abcdef0123456789abcdef" },
                "difficulty": { "literal": "1" },
            })),
            module("pow-strict", "proof-of-work", &["storage", "client", "clock", "logging"], serde_json::json!({
                "secret": { "literal": "0123456789abcdef0123456789abcdef" },
                "difficulty": { "literal": "1" },
                "browser_checks": { "literal": "true" },
            })),
            module("sso", "oidc", &["storage", "outbound-http", "clock", "secure-random", "logging"], serde_json::json!({
                "issuer_url": { "literal": oidc::issuer() },
                "client_id": { "literal": "ksbh" },
                "client_secret": { "literal": "e2e-client-secret" },
                "allow-private-networks": { "literal": "true" },
            })),
            module("sso-refresh", "oidc", &["storage", "outbound-http", "clock", "secure-random", "logging"], serde_json::json!({
                "issuer_url": { "literal": oidc::issuer() },
                "client_id": { "literal": "ksbh" },
                "client_secret": { "literal": "e2e-client-secret" },
                "allow-private-networks": { "literal": "true" },
                "session_ttl_seconds": { "literal": "2" },
                "enable_refresh": { "literal": "true" },
            })),
            module("sso-expiring", "oidc", &["storage", "outbound-http", "clock", "secure-random", "logging"], serde_json::json!({
                "issuer_url": { "literal": oidc::issuer() },
                "client_id": { "literal": "ksbh" },
                "client_secret": { "literal": "e2e-client-secret" },
                "allow-private-networks": { "literal": "true" },
                "session_ttl_seconds": { "literal": "2" },
                "enable_refresh": { "literal": "false" },
            })),
            serde_json::json!({ "name": "closed", "type": "not-loaded", "weight": 0 }),
            serde_json::json!({ "name": "open", "type": "not-loaded", "weight": 0, "failure_policy": "fail-open" }),
        ],
        "ingresses": [at("paths-public", paths::HOST, "/", &[]), at("paths-admin", paths::HOST, "/admin", &["no-such-module"]), at("split-public", paths::SSO_HOST, "/", &[]), at("split-admin", paths::SSO_HOST, "/admin", &["sso"]), ingress("typo.test", "no-such-module"), ingress("closed.test", "closed"), ingress("open.test", "open"), ingress("limit.test", "limit"), ingress("busy.test", "limit-high"), ingress("scan.test", "scan"), ingress("pow.test", "pow"), ingress("strict.test", "pow-strict"), ingress(oidc::HOST, "sso"), ingress(oidc::OTHER_HOST, "sso"), ingress(oidc::REFRESH_HOST, "sso-refresh"), ingress(oidc::EXPIRING_HOST, "sso-expiring"), at("notfound", not_found::PAGE_HOST, "/", &[]), at("partial", not_found::PARTIAL_HOST, "/app", &[])],
    });
    let config = serde_json::json!({
        "listeners": {
            "http": format!("127.0.0.1:{PORT}"),
            "https": format!("127.0.0.1:{}", PORT + 1),
            "metrics": format!("127.0.0.1:{}", PORT + 2),
        },
        "provider": { "type": "file", "path": dir.join("provider.yaml") },
        "static_files": { "path": dir },
        "modules": { "modules_directory": modules_dir, "callback_path": "/_ksbh/modules/" },
        "server": { "grace_period_seconds": 0 },
        // Small, so the OIDC test can send more anonymous requests than the store has room for.
        "storage": { "memory_max_entries": 500 },
        "proxy": {
            "trusted_proxies": ["127.0.0.1/32"],
            "https_redirect": "off",
            "not_found": { "host": not_found::PAGE_HOST, "path": "/404" },
        },
        "wasm": { "allowed_capabilities": ["logging", "client", "storage", "clock", "outbound-http", "secure-random"] },
    });
    // JSON is valid YAML, which is what both files are read as.
    ::std::fs::write(dir.join("provider.yaml"), provider.to_string())?;
    ::std::fs::write(dir.join("ksbh.yaml"), config.to_string())?;

    let upstream = client::serve_upstream(UPSTREAM_PORT).await?;
    let log = ::std::fs::File::create(dir.join("ksbh.log"))?;
    let mut command = Command::new(&binary);
    command
        .current_dir(&dir)
        .env("KSBH_CONFIG_FILE", dir.join("ksbh.yaml"))
        .env("SSL_CERT_FILE", dir.join("ca.crt"))
        .stdout(Stdio::from(log.try_clone()?))
        .stderr(Stdio::from(log));
    if let Some((_, port)) = &database {
        command.env(
            "KSBH__STORAGE__POSTGRES_URL",
            format!("postgres://postgres:e2e@127.0.0.1:{port}/postgres"),
        );
    }
    let _ksbh = Ksbh(command.spawn()?);

    let client = Client::new(PORT)?;
    let mut waited = 0;
    loop {
        let mut ready = true;
        for (host, status) in [("limit.test", 200), ("scan.test", 200), ("pow.test", 401)] {
            let response = client.get(host, "203.0.113.1", "/", None).await;
            ready &= response.is_ok_and(|response| response.status == status);
        }
        if ready {
            break;
        }
        waited += 1;
        anyhow::ensure!(
            waited < 240,
            "ksbh did not become ready, see target/e2e/ksbh.log"
        );
        tokio::time::sleep(Duration::from_millis(500)).await;
    }

    println!("e2e binary, storage: {storage:?}");
    let mut result = attacks::run(&client).await;
    if result.is_ok() {
        result = proof_of_work::run(&client).await;
    }
    if result.is_ok() {
        result = oidc::run(&client).await;
    }
    if result.is_ok() {
        result = hardening::run(&client).await;
    }
    if result.is_ok() {
        result = unavailable::run(&client).await;
    }
    if result.is_ok() {
        result = paths::run().await;
    }
    if result.is_ok() {
        result = not_found::run(&client).await;
    }
    if result.is_ok() {
        result = error_pages::run(&client).await;
    }
    // A run that never wrote to Postgres would pass everything above from memory.
    if result.is_ok()
        && let Some((container, _)) = &database
    {
        let id = container.id();
        let shell = Shell::new()?;
        let rows = xshell::cmd!(
            shell,
            "docker exec {id} psql -U postgres -tAc 'SELECT count(*) FROM ksbh_storage'"
        )
        .read()?;
        if rows.trim() == "0" {
            result = Err(anyhow::anyhow!("nothing was written to Postgres"));
        }
    }
    // The next storage mode binds the same port.
    upstream.abort();
    #[expect(
        clippy::let_underscore_must_use,
        reason = "the task was aborted, this only waits for it to end"
    )]
    let _ = upstream.await;

    result
}
