//! A certificate issued and then renewed by a real ACME client (lego) against Let's Encrypt's test
//! server (Pebble), with the HTTP-01 challenge answered through KSBH.

use ::std::{path::Path, time::Duration};

use serde_json::json;
use testcontainers::{GenericImage, ImageExt, core::WaitFor, runners::AsyncRunner};
use xshell::{Shell, cmd};

use super::env::{Env, port};
use crate::e2e::network::job_container;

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

    // Pebble and lego share this process's network, so they and KSBH reach each other on loopback.
    let network = match job_container()? {
        None => "host".to_string(),
        // Containers that share a network also share this file, and Docker refuses `with_host`.
        Some(id) => {
            let hosts = ::std::fs::read_to_string("/etc/hosts")?;
            ::std::fs::write("/etc/hosts", format!("{hosts}127.0.0.1 drill.test\n"))?;
            format!("container:{id}")
        }
    };
    let config = json!({ "pebble": {
        "listenAddress": "127.0.0.1:14000", "managementListenAddress": "127.0.0.1:15000",
        "certificate": "test/certs/localhost/cert.pem", "privateKey": "test/certs/localhost/key.pem",
        "httpPort": super::env::port(10), "tlsPort": 22418,
    }});
    let mut pebble = GenericImage::new("ghcr.io/letsencrypt/pebble", "2.8.0")
        .with_wait_for(WaitFor::message_on_stdout("Listening on"))
        .with_network(&network)
        .with_env_var("PEBBLE_VA_NOSLEEP", "1")
        .with_env_var("PEBBLE_WFE_NONCEREJECT", "0")
        .with_env_var("PEBBLE_AUTHZREUSE", "0")
        .with_cmd(["-config", "/drill.json"])
        .with_copy_to("/drill.json", config.to_string().into_bytes());
    if network == "host" {
        pebble = pebble.with_host(
            "drill.test",
            testcontainers::core::Host::Addr(::std::net::IpAddr::from([127, 0, 0, 1])),
        );
    }
    let pebble = pebble.start().await?;
    let id = pebble.id();
    cmd!(shell, "docker cp {id}:/test/certs/pebble.minica.pem ca.crt")
        .quiet()
        .ignore_stdout()
        .ignore_stderr()
        .run()?;

    // One container for both steps, because lego renews from what it wrote when it issued. Files
    // are copied, because Docker cannot mount a directory that only exists in a CI job.
    let lego = GenericImage::new("goacme/lego", "v4.25.2")
        .with_entrypoint("sleep")
        .with_network(&network)
        .with_env_var("LEGO_CA_CERTIFICATES", "/ca.crt")
        .with_cmd(["600"])
        .with_copy_to("/ca.crt", ::std::fs::read(env.dir.join("ca.crt"))?)
        .start()
        .await?;
    let lego = lego.id();
    let steps: [(&str, &[&str]); 2] = [
        ("issued", &["run"]),
        ("renewed", &["renew", "--days", "9999", "--no-random-sleep"]),
    ];
    for (what, action) in steps {
        cmd!(shell, "docker exec {lego} /lego --server https://localhost:14000/dir --accept-tos --email drill@example.com --domains drill.test --path /data --http --http.port 127.0.0.1:22416 {action...}")
            .quiet()
            .ignore_stdout()
            .ignore_stderr()
            .run()
            .map_err(|error| anyhow::anyhow!("the certificate could not be {what} through ksbh: {error}"))?;
        for extension in ["key", "crt"] {
            cmd!(
                shell,
                "docker cp {lego}:/data/certificates/drill.test.{extension} tls.{extension}"
            )
            .quiet()
            .ignore_stdout()
            .ignore_stderr()
            .run()?;
        }
        wait_until_served(&env.dir, "tls.crt")
            .await
            .map_err(|error| error.context(format!("the certificate was {what}")))?;
    }
    Ok(())
}
