//! What happens to TLS when certificate files change under a running KSBH.

use ::std::time::Duration;

use serde_json::json;
use xshell::{Shell, cmd};

use super::env::{Env, port};

/// The subject of the certificate KSBH presents for `drill.test`.
fn served() -> anyhow::Result<String> {
    let shell = Shell::new()?;
    let address = format!("127.0.0.1:{}", port(11));
    let handshake = cmd!(
        shell,
        "openssl s_client -connect {address} -servername drill.test"
    )
    .stdin("")
    .quiet()
    .ignore_status()
    .ignore_stderr()
    .read()?;
    Ok(handshake
        .lines()
        .find(|line| line.starts_with("subject="))
        .unwrap_or("no certificate")
        .to_string())
}

pub async fn renewed_on_disk() -> anyhow::Result<()> {
    let mut env = Env::new("cert-renewed-on-disk").await?;
    let shell = Shell::new()?;
    shell.change_dir(&env.dir);
    cmd!(shell, "openssl req -x509 -newkey rsa:2048 -nodes -days 1 -addext subjectAltName=DNS:drill.test -subj /O=first/CN=drill.test -keyout tls.key -out tls.crt").quiet().ignore_stderr().run()?;
    env.start(&json!({
        "certificates": [{ "name": "drill", "hosts": ["drill.test"],
            "certificate-chain": { "file": "tls.crt" }, "private-key": { "file": "tls.key" } }],
        "modules": [], "ingresses": [Env::site("drill.test", &[])],
    }))
    .await?;
    let before = served()?;
    anyhow::ensure!(before.contains("first"), "setup: ksbh serves `{before}`");

    cmd!(shell, "openssl req -x509 -newkey rsa:2048 -nodes -days 1 -addext subjectAltName=DNS:drill.test -subj /O=renewed/CN=drill.test -keyout tls.key -out tls.crt").quiet().ignore_stderr().run()?;
    for _ in 0..30 {
        if served()?.contains("renewed") {
            return Ok(());
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
    anyhow::bail!(
        "the certificate and key were replaced on disk, and 30s later ksbh still serves `{}`",
        served()?
    )
}

pub async fn wrong_key() -> anyhow::Result<()> {
    let mut env = Env::new("cert-with-wrong-key").await?;
    let shell = Shell::new()?;
    shell.change_dir(&env.dir);
    cmd!(shell, "openssl req -x509 -newkey rsa:2048 -nodes -days 1 -addext subjectAltName=DNS:drill.test -subj /O=good/CN=drill.test -keyout good.key -out good.crt").quiet().ignore_stderr().run()?;
    cmd!(shell, "openssl req -x509 -newkey rsa:2048 -nodes -days 1 -addext subjectAltName=DNS:drill.test -subj /O=mismatched/CN=drill.test -keyout other.key -out mismatched.crt").quiet().ignore_stderr().run()?;
    let provider = |chain: &str, key: &str| {
        json!({
            "certificates": [{ "name": "drill", "hosts": ["drill.test"],
                "certificate-chain": { "file": chain }, "private-key": { "file": key } }],
            "modules": [], "ingresses": [Env::site("drill.test", &[])],
        })
    };
    env.start(&provider("good.crt", "good.key")).await?;
    anyhow::ensure!(
        served()?.contains("good"),
        "setup: ksbh serves `{}`",
        served()?
    );

    // The operator points the config at a new certificate, with the wrong key next to it.
    // A new site in the same edit shows that the edit was read.
    let mut edited = provider("mismatched.crt", "good.key");
    if let Some(ingresses) = edited
        .get_mut("ingresses")
        .and_then(serde_json::Value::as_array_mut)
    {
        ingresses.push(Env::site("new.test", &[]));
    }
    ::std::fs::write(env.dir.join("provider.yaml"), edited.to_string())?;
    env.expect(10, "new.test", "/", "backend user=")
        .await
        .map_err(|error| error.context("the edited config was not applied"))?;
    let after = served()?;
    anyhow::ensure!(
        after.contains("good"),
        "a certificate that does not match its key replaced a working one, ksbh now serves `{after}`"
    );
    env.expect(3, "drill.test", "/", "backend user=").await
}

pub async fn half_written() -> anyhow::Result<()> {
    let mut env = Env::new("cert-half-written").await?;
    let shell = Shell::new()?;
    shell.change_dir(&env.dir);
    cmd!(shell, "openssl req -x509 -newkey rsa:2048 -nodes -days 1 -addext subjectAltName=DNS:drill.test -subj /O=good/CN=drill.test -keyout tls.key -out tls.crt").quiet().ignore_stderr().run()?;
    let mut provider = json!({
        "certificates": [{ "name": "drill", "hosts": ["drill.test"],
            "certificate-chain": { "file": "tls.crt" }, "private-key": { "file": "tls.key" } }],
        "modules": [], "ingresses": [Env::site("drill.test", &[])],
    });
    env.start(&provider).await?;

    let full = ::std::fs::read_to_string(env.dir.join("tls.crt"))?;
    let half: String = full.chars().take(full.len() / 2).collect();
    ::std::fs::write(env.dir.join("tls.crt"), half)?;
    if let Some(ingresses) = provider
        .get_mut("ingresses")
        .and_then(serde_json::Value::as_array_mut)
    {
        ingresses.push(Env::site("new.test", &[]));
    }
    ::std::fs::write(env.dir.join("provider.yaml"), provider.to_string())?;

    tokio::time::sleep(Duration::from_secs(5)).await;
    let after = served()?;
    anyhow::ensure!(
        after.contains("good"),
        "a truncated certificate file replaced a working one, ksbh now serves `{after}`"
    );
    env.expect(10, "new.test", "/", "backend user=")
        .await
        .map_err(|error| {
            error.context("a broken certificate file stopped an unrelated new site from going live")
        })
}
