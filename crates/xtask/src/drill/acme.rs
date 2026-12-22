//! A certificate issued and then renewed by a real ACME client (lego) against Let's Encrypt's test
//! server (Pebble), with the HTTP-01 challenge answered through KSBH.

use ::std::{path::Path, time::Duration};

use serde_json::json;
use testcontainers::{GenericImage, ImageExt, core::WaitFor, runners::AsyncRunner};
use xshell::{Shell, cmd};

use super::env::{Env, port};

/// Waits for KSBH to present the certificate that is in `certificate`.
async fn wait_until_served(dir: &Path, certificate: &str) -> anyhow::Result<()> {
    let shell = Shell::new()?;
    shell.change_dir(dir);
    let wanted = cmd!(shell, "openssl x509 -noout -serial -in {certificate}")
        .quiet()
        .read()?;
    let address = format!("127.0.0.1:{}", port(11));
    let mut served = String::new();
    for _ in 0..30 {
        let handshake = cmd!(
            shell,
            "openssl s_client -connect {address} -servername drill.test"
        )
        .stdin("")
        .quiet()
        .ignore_status()
        .ignore_stderr()
        .read()?;
        served = cmd!(shell, "openssl x509 -noout -serial")
            .stdin(handshake)
            .quiet()
            .ignore_status()
            .ignore_stderr()
            .read()?;
        if served == wanted {
            return Ok(());
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
    anyhow::bail!("30s after it was written, ksbh serves `{served}` instead of `{wanted}`")
}

pub async fn issue_and_renew() -> anyhow::Result<()> {
    let mut env = Env::new("acme").await?;
    let shell = Shell::new()?;
    shell.change_dir(&env.dir);
    cmd!(shell, "openssl req -x509 -newkey rsa:2048 -nodes -days 1 -addext subjectAltName=DNS:drill.test -subj /CN=drill.test -keyout tls.key -out tls.crt").quiet().ignore_stderr().run()?;

    // cert-manager's layout: the site redirects to HTTPS, the challenge path has its own route
    // that opts out of the redirect.
    env.vars
        .push(("KSBH__PROXY__HTTPS_REDIRECT", "on".to_string()));
    env.start(&json!({
        "certificates": [{ "name": "drill", "hosts": ["drill.test"],
            "certificate-chain": { "file": "tls.crt" }, "private-key": { "file": "tls.key" } }],
        "ingresses": [Env::site("drill.test", &[]), {
            "name": "challenge", "host": "drill.test", "excluded_modules": ["https-redirect"], "paths": [{
                "path": "/.well-known/acme-challenge", "type": "prefix",
                "target": { "service": { "host": "127.0.0.1", "port": 22416 } },
            }],
        }],
    }))
    .await?;
    env.expect(30, "drill.test", "/", "HTTP/1.1 301").await?;

    // Host networking, so Pebble reaches KSBH on loopback.
    let config = json!({ "pebble": {
        "listenAddress": "127.0.0.1:14000", "managementListenAddress": "127.0.0.1:15000",
        "certificate": "test/certs/localhost/cert.pem", "privateKey": "test/certs/localhost/key.pem",
        "httpPort": super::env::port(10), "tlsPort": 22418,
    }});
    let pebble = GenericImage::new("ghcr.io/letsencrypt/pebble", "2.8.0")
        .with_wait_for(WaitFor::message_on_stdout("Listening on"))
        .with_network("host")
        .with_host(
            "drill.test",
            testcontainers::core::Host::Addr(::std::net::IpAddr::from([127, 0, 0, 1])),
        )
        .with_env_var("PEBBLE_VA_NOSLEEP", "1")
        .with_env_var("PEBBLE_WFE_NONCEREJECT", "0")
        .with_env_var("PEBBLE_AUTHZREUSE", "0")
        .with_cmd(["-config", "/drill.json"])
        .with_copy_to("/drill.json", config.to_string().into_bytes())
        .start()
        .await?;
    let id = pebble.id();
    cmd!(shell, "docker cp {id}:/test/certs/pebble.minica.pem ca.crt")
        .quiet()
        .ignore_stdout()
        .ignore_stderr()
        .run()?;

    ::std::fs::create_dir(env.dir.join("acme"))?;
    let user = format!(
        "{}:{}",
        cmd!(shell, "id -u").quiet().read()?,
        cmd!(shell, "id -g").quiet().read()?
    );
    let data = format!("{}:/data", env.dir.join("acme").display());
    let ca = format!("{}:/ca.crt:ro", env.dir.join("ca.crt").display());
    let steps: [(&str, &[&str]); 2] = [
        ("issued", &["run"]),
        ("renewed", &["renew", "--days", "9999", "--no-random-sleep"]),
    ];
    for (what, action) in steps {
        cmd!(shell, "docker run --rm --network host --user {user} -v {data} -v {ca} -e LEGO_CA_CERTIFICATES=/ca.crt goacme/lego:v4.25.2 --server https://localhost:14000/dir --accept-tos --email drill@example.com --domains drill.test --path /data --http --http.port 127.0.0.1:22416 {action...}")
            .quiet()
            .ignore_stdout()
            .ignore_stderr()
            .run()
            .map_err(|error| anyhow::anyhow!("the certificate could not be {what} through ksbh: {error}"))?;
        ::std::fs::copy(
            env.dir.join("acme/certificates/drill.test.key"),
            env.dir.join("tls.key"),
        )?;
        ::std::fs::copy(
            env.dir.join("acme/certificates/drill.test.crt"),
            env.dir.join("tls.crt"),
        )?;
        wait_until_served(&env.dir, "tls.crt")
            .await
            .map_err(|error| error.context(format!("the certificate was {what}")))?;
    }
    Ok(())
}
