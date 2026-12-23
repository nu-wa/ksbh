//! The OIDC module against Authentik (server, worker and Postgres in containers).
//!
//! KSBH plays two roles: it protects `sso.test`, and it terminates TLS in front of Authentik,
//! which is where its own OIDC module reaches the issuer. The test plays the browser and talks to
//! Authentik's plain HTTP port.

mod browser;
mod containers;

use ::std::process::{Command, Stdio};

use xshell::{Shell, cmd};

use super::{Ksbh, client::Client};
use crate::{REPO_ROOT, bench::guests};

const PORT: u16 = 22340;
const HTTPS_PORT: u16 = 22341;
const AUTHENTIK_PORT: u16 = 22342;
const UPSTREAM_PORT: u16 = 22343;
const HOST: &str = "sso.test";
const ADDRESS: &str = "203.0.113.230";

pub async fn run() -> anyhow::Result<()> {
    let shell = Shell::new()?;
    shell.change_dir(REPO_ROOT);
    let binary = crate::build::test_binary()?;

    let dir = ::std::path::Path::new(REPO_ROOT).join("target/e2e-authentik");
    let modules_dir = dir.join("modules");
    ::std::fs::create_dir_all(dir.join("static"))?;
    guests::prepare(&modules_dir)?;

    shell.change_dir(&dir);
    cmd!(shell, "openssl req -x509 -newkey rsa:2048 -nodes -days 1 -subj /CN=ksbh-e2e-ca -keyout ca.key -out ca.crt")
        .quiet()
        .ignore_stderr()
        .run()?;
    shell.write_file(
        "leaf.ext",
        "subjectAltName=DNS:localhost\nbasicConstraints=CA:FALSE\nextendedKeyUsage=serverAuth\n",
    )?;
    cmd!(
        shell,
        "openssl req -newkey rsa:2048 -nodes -subj /CN=localhost -keyout leaf.key -out leaf.csr"
    )
    .quiet()
    .ignore_stderr()
    .run()?;
    cmd!(shell, "openssl x509 -req -in leaf.csr -CA ca.crt -CAkey ca.key -CAcreateserial -days 1 -extfile leaf.ext -out leaf.crt")
        .quiet()
        .ignore_stderr()
        .run()?;

    println!("e2e authentik (the first run pulls the images, startup takes a few minutes)");
    let _containers = containers::start().await?;

    let ingress = |host: &str, modules: &[&str], port: u16| {
        serde_json::json!({ "name": host, "host": host, "modules": modules, "paths": [{
            "path": "/", "type": "prefix",
            "target": { "service": { "host": "127.0.0.1", "port": port } },
        }]})
    };
    let provider = serde_json::json!({
        "certificates": [{
            "name": "localhost", "hosts": ["localhost"],
            "certificate-chain": { "file": "leaf.crt" },
            "private-key": { "file": "leaf.key" },
        }],
        "modules": [{
            "name": "sso", "type": "oidc", "weight": 0,
            "capabilities": ["storage", "outbound-http", "clock", "secure-random", "logging"],
            "config": {
                "issuer_url": { "literal": format!("https://localhost:{HTTPS_PORT}/application/o/ksbh/") },
                "client_id": { "literal": "ksbh" },
                "client_secret": { "literal": "e2e-client-secret" },
                "allow-private-networks": { "literal": "true" },
            },
        }],
        "ingresses": [ingress(HOST, &["sso"], UPSTREAM_PORT), ingress("localhost", &[], AUTHENTIK_PORT)],
    });
    let config = serde_json::json!({
        "listeners": {
            "http": format!("127.0.0.1:{PORT}"),
            "https": format!("127.0.0.1:{HTTPS_PORT}"),
            "metrics": format!("127.0.0.1:{}", PORT + 4),
        },
        "provider": { "type": "file", "path": dir.join("provider.yaml") },
        "static_files": { "path": dir.join("static") },
        "modules": { "modules_directory": modules_dir, "callback_path": "/_ksbh/modules/" },
        "server": { "grace_period_seconds": 0 },
        "proxy": { "trusted_proxies": ["127.0.0.1/32"], "https_redirect": "off" },
        "wasm": {
            "allowed_capabilities": ["logging", "storage", "clock", "outbound-http", "secure-random"],
            "timeout": "25s",
            "outbound_http_timeout": "10s",
        },
    });
    ::std::fs::write(dir.join("provider.yaml"), provider.to_string())?;
    ::std::fs::write(dir.join("ksbh.yaml"), config.to_string())?;

    let upstream = super::client::serve_upstream(UPSTREAM_PORT).await?;
    let log = ::std::fs::File::create(dir.join("ksbh.log"))?;
    let _ksbh = Ksbh(
        Command::new(&binary)
            .current_dir(&dir)
            .env("KSBH_CONFIG_FILE", dir.join("ksbh.yaml"))
            .env("SSL_CERT_FILE", dir.join("ca.crt"))
            .stdout(Stdio::from(log.try_clone()?))
            .stderr(Stdio::from(log))
            .spawn()?,
    );

    let client = Client::new(PORT)?;
    let mut first = None;
    for _ in 0..120 {
        if let Ok(response) = client.get(HOST, ADDRESS, "/private?page=2", None).await
            && response.status == 302
        {
            first = Some(response);
            break;
        }
        tokio::time::sleep(::std::time::Duration::from_millis(500)).await;
    }
    let Some(first) = first else {
        anyhow::bail!("ksbh never redirected to Authentik, see target/e2e-authentik/ksbh.log");
    };
    let authorize = first.location.unwrap_or_default();
    anyhow::ensure!(
        authorize.contains("/application/o/authorize/")
            && authorize.contains("code_challenge_method=S256"),
        "expected a redirect to Authentik with PKCE, got {authorize}"
    );
    let Some(cookie) = first.cookie else {
        anyhow::bail!("the redirect to Authentik set no session cookie");
    };
    println!("  ok  authentik: a visitor is sent to the provider, with PKCE");

    let callback = browser::sign_in(&authorize).await?;
    let (path, _state) = callback
        .split_once("&state=")
        .ok_or_else(|| anyhow::anyhow!("Authentik's callback has no state: {callback}"))?;
    let forged = format!("{path}&state=not-the-state");
    let response = client.get(HOST, ADDRESS, &forged, Some(&cookie)).await?;
    anyhow::ensure!(
        response.status == 400,
        "a forged state got {}",
        response.status
    );
    println!("  ok  authentik: a callback with the wrong state is refused");

    let again = client
        .get(HOST, ADDRESS, "/private?page=2", Some(&cookie))
        .await?;
    let callback = browser::sign_in(&again.location.unwrap_or_default()).await?;
    let done = client
        .get(HOST, ADDRESS, &callback, again.cookie.as_deref())
        .await?;
    anyhow::ensure!(
        done.status == 302 && done.location.as_deref() == Some("/private?page=2"),
        "the callback answered {} to {:?}: {}",
        done.status,
        done.location,
        done.body
    );
    println!("  ok  authentik: signing in returns to the page that was asked for");

    let Some(signed_in) = done.cookie.filter(|issued| *issued != cookie) else {
        anyhow::bail!("signing in did not issue a new session cookie");
    };
    for (cookie, expected, what) in [
        (
            Some(cookie.as_str()),
            302,
            "the session from before the login is not signed in",
        ),
        (
            Some(signed_in.as_str()),
            200,
            "a signed-in session reaches the backend",
        ),
        (None, 302, "another visitor is still asked to sign in"),
    ] {
        let response = client.get(HOST, ADDRESS, "/private", cookie).await?;
        anyhow::ensure!(
            response.status == expected,
            "{what}: got {}",
            response.status
        );
        println!("  ok  authentik: {what}");
    }

    upstream.abort();
    Ok(())
}
