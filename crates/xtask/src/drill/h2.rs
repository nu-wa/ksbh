//! HTTP/2 attacks and limits: rapid reset, idle connections and the request head limit.

use ::std::{sync::Arc, time::Duration};

use serde_json::json;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
    task::JoinSet,
};
use tokio_rustls::{
    TlsConnector,
    rustls::{
        ClientConfig, RootCertStore,
        crypto::aws_lc_rs,
        pki_types::{CertificateDer, ServerName, pem::PemObject},
    },
};
use xshell::{Shell, cmd};

use super::env::{Env, get, port};

pub async fn rapid_reset() -> anyhow::Result<()> {
    let mut env = Env::new("h2-rapid-reset").await?;
    let shell = Shell::new()?;
    shell.change_dir(&env.dir);
    cmd!(shell, "openssl req -x509 -newkey rsa:2048 -nodes -days 1 -addext subjectAltName=DNS:drill.test -addext basicConstraints=critical,CA:FALSE -subj /CN=drill.test -keyout tls.key -out tls.crt").quiet().ignore_stderr().run()?;
    env.start(&json!({
        "certificates": [{ "name": "drill", "hosts": ["drill.test"],
            "certificate-chain": { "file": "tls.crt" }, "private-key": { "file": "tls.key" } }],
        "modules": [], "ingresses": [Env::site("drill.test", &[]), Env::site("plain.test", &[])],
    }))
    .await?;
    env.expect(10, "plain.test", "/", "backend user=").await?;

    let mut roots = RootCertStore::empty();
    roots.add(CertificateDer::from_pem_file(env.dir.join("tls.crt"))?)?;
    let mut tls = ClientConfig::builder_with_provider(Arc::new(aws_lc_rs::default_provider()))
        .with_safe_default_protocol_versions()?
        .with_root_certificates(roots)
        .with_no_client_auth();
    tls.alpn_protocols = vec![b"h2".to_vec()];
    let connector = TlsConnector::from(Arc::new(tls));

    let Some(pid) = env.pid() else {
        anyhow::bail!("setup: ksbh is not running");
    };
    let memory_mib = move || -> anyhow::Result<u64> {
        let status = ::std::fs::read_to_string(format!("/proc/{pid}/status"))?;
        let kib = status
            .lines()
            .find_map(|line| line.strip_prefix("VmRSS:"))
            .and_then(|value| value.split_whitespace().next()?.parse::<u64>().ok());
        kib.map(|kib| kib / 1024)
            .ok_or_else(|| anyhow::anyhow!("ksbh is gone"))
    };
    let memory_before = memory_mib()?;

    let end = tokio::time::Instant::now() + Duration::from_secs(20);
    let mut attackers = JoinSet::new();
    for _ in 0..8 {
        let connector = connector.clone();
        attackers.spawn(async move {
            let mut streams = 0u64;
            let mut connections = 0u64;
            while tokio::time::Instant::now() < end {
                let tcp = TcpStream::connect(("127.0.0.1", port(11))).await?;
                let name = ServerName::try_from("drill.test")?;
                let tls = connector.connect(name, tcp).await?;
                anyhow::ensure!(
                    tls.get_ref().1.alpn_protocol() == Some(b"h2"),
                    "setup: ksbh did not negotiate h2"
                );
                connections += 1;
                let (mut read, mut write) = tokio::io::split(tls);
                let reader = tokio::spawn(async move {
                    let mut buffer = [0u8; 16384];
                    while let Ok(1..) = read.read(&mut buffer).await {}
                });
                // The connection preface and an empty SETTINGS frame.
                let mut frames = b"PRI * HTTP/2.0\r\n\r\nSM\r\n\r\n\0\0\0\x04\0\0\0\0\0".to_vec();
                let mut id = 1u32;
                while tokio::time::Instant::now() < end && !reader.is_finished() {
                    for _ in 0..100 {
                        // HEADERS: GET https://drill.test/, then RST_STREAM with CANCEL.
                        frames.extend_from_slice(&[0, 0, 15, 1, 5]);
                        frames.extend_from_slice(&id.to_be_bytes());
                        frames.extend_from_slice(b"\x82\x87\x84\x41\x0adrill.test");
                        frames.extend_from_slice(&[0, 0, 4, 3, 0]);
                        frames.extend_from_slice(&id.to_be_bytes());
                        frames.extend_from_slice(&8u32.to_be_bytes());
                        id += 2;
                    }
                    let sent = tokio::time::timeout(Duration::from_secs(2), async {
                        write.write_all(&frames).await?;
                        write.flush().await
                    })
                    .await;
                    frames.clear();
                    if !matches!(sent, Ok(Ok(()))) {
                        break;
                    }
                    streams += 100;
                    tokio::time::sleep(Duration::from_millis(2)).await;
                }
                reader.abort();
            }
            Ok((streams, connections))
        });
    }

    let mut slowest = Duration::ZERO;
    let mut peak = memory_before;
    while tokio::time::Instant::now() < end {
        let started = tokio::time::Instant::now();
        env.expect(10, "plain.test", "/", "backend user=")
            .await
            .map_err(|error| error.context("another site stopped answering during the attack"))?;
        slowest = slowest.max(started.elapsed());
        peak = peak.max(memory_mib()?);
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    let mut streams = 0;
    let mut connections = 0;
    while let Some(result) = attackers.join_next().await {
        let (sent, opened) = result??;
        streams += sent;
        connections += opened;
    }
    eprintln!(
        "          {streams} cancelled streams over {connections} connections, slowest answer {slowest:.0?}, memory {memory_before} -> {peak} MiB"
    );
    anyhow::ensure!(
        streams > 10_000,
        "only {streams} streams were cancelled, so there was hardly an attack"
    );
    anyhow::ensure!(
        slowest < Duration::from_secs(2),
        "another site took {slowest:.1?} to answer during the attack"
    );
    anyhow::ensure!(
        peak < memory_before + 512,
        "memory grew from {memory_before} to {peak} MiB during the attack"
    );
    Ok(())
}

/// An HTTP/2 connection with no requests on it is closed, whether or not the client ever sent the
/// HTTP/2 preface. Otherwise idle clients hold connections forever.
pub async fn idle_connection() -> anyhow::Result<()> {
    let mut env = Env::new("h2-idle-connection").await?;
    let shell = Shell::new()?;
    shell.change_dir(&env.dir);
    cmd!(shell, "openssl req -x509 -newkey rsa:2048 -nodes -days 1 -addext subjectAltName=DNS:drill.test -addext basicConstraints=critical,CA:FALSE -subj /CN=drill.test -keyout tls.key -out tls.crt").quiet().ignore_stderr().run()?;
    env.start(&json!({
        "certificates": [{ "name": "drill", "hosts": ["drill.test"],
            "certificate-chain": { "file": "tls.crt" }, "private-key": { "file": "tls.key" } }],
        "modules": [], "ingresses": [Env::site("drill.test", &[])],
    }))
    .await?;
    env.expect(10, "drill.test", "/", "backend user=").await?;

    let mut roots = RootCertStore::empty();
    roots.add(CertificateDer::from_pem_file(env.dir.join("tls.crt"))?)?;
    let mut tls = ClientConfig::builder_with_provider(Arc::new(aws_lc_rs::default_provider()))
        .with_safe_default_protocol_versions()?
        .with_root_certificates(roots)
        .with_no_client_auth();
    tls.alpn_protocols = vec![b"h2".to_vec()];
    let connector = TlsConnector::from(Arc::new(tls));

    let mut clients = JoinSet::new();
    for (what, hello) in [
        (
            "an HTTP/2 connection with no requests",
            b"PRI * HTTP/2.0\r\n\r\nSM\r\n\r\n\0\0\0\x04\0\0\0\0\0".as_slice(),
        ),
        ("a connection that negotiated h2 and sent nothing", &[]),
        (
            "an HTTP/2 connection that sent one request and then nothing",
            b"PRI * HTTP/2.0\r\n\r\nSM\r\n\r\n\0\0\0\x04\0\0\0\0\0\0\0\x0f\x01\x05\0\0\0\x01\x82\x87\x84\x41\x0adrill.test"
                .as_slice(),
        ),
    ] {
        let connector = connector.clone();
        clients.spawn(async move {
            let tcp = TcpStream::connect(("127.0.0.1", port(11))).await?;
            let name = ServerName::try_from("drill.test")?;
            let mut tls = connector.connect(name, tcp).await?;
            tls.write_all(hello).await?;
            tls.flush().await?;
            let started = tokio::time::Instant::now();
            let closed = tokio::time::timeout(Duration::from_secs(100), async {
                let mut buffer = [0u8; 4096];
                while let Ok(1..) = tls.read(&mut buffer).await {}
            })
            .await;
            anyhow::Ok((what, closed.is_ok(), started.elapsed()))
        });
    }

    let mut open = Vec::new();
    while let Some(result) = clients.join_next().await {
        let (what, closed, elapsed) = result??;
        anyhow::ensure!(
            elapsed > Duration::from_secs(45),
            "{what} was closed after only {elapsed:.0?}"
        );
        if !closed {
            open.push(what);
        }
    }
    anyhow::ensure!(
        open.is_empty(),
        "still open after 100s: {}",
        open.join(", ")
    );
    Ok(())
}

/// `proxy.max_request_head_bytes` limits the request head on HTTP/1 and on HTTP/2.
pub async fn head_limit() -> anyhow::Result<()> {
    let mut env = Env::new("request-head-limit").await?;
    env.vars.push((
        "KSBH__PROXY__MAX_REQUEST_HEAD_BYTES",
        (16 * 1024).to_string(),
    ));
    let shell = Shell::new()?;
    shell.change_dir(&env.dir);
    cmd!(shell, "openssl req -x509 -newkey rsa:2048 -nodes -days 1 -addext subjectAltName=DNS:drill.test -addext basicConstraints=critical,CA:FALSE -subj /CN=drill.test -keyout tls.key -out tls.crt").quiet().ignore_stderr().run()?;
    env.start(&json!({
        "certificates": [{ "name": "drill", "hosts": ["drill.test"],
            "certificate-chain": { "file": "tls.crt" }, "private-key": { "file": "tls.key" } }],
        "modules": [], "ingresses": [Env::site("drill.test", &[]), Env::site("plain.test", &[])],
    }))
    .await?;
    env.expect(10, "plain.test", "/", "backend user=").await?;

    let mut problems = Vec::new();
    for (size, allowed) in [(10 * 1024, true), (20 * 1024, false)] {
        let answer = get(
            "plain.test",
            "/",
            &format!("x-pad: {}\r\n", "a".repeat(size)),
        )
        .await
        .unwrap_or_default();
        let status = answer.lines().next().unwrap_or("nothing");
        if answer.starts_with("HTTP/1.1 200") != allowed {
            problems.push(format!("HTTP/1 head of {} KiB got `{status}`", size / 1024));
        }
    }

    let mut roots = RootCertStore::empty();
    roots.add(CertificateDer::from_pem_file(env.dir.join("tls.crt"))?)?;
    let mut tls = ClientConfig::builder_with_provider(Arc::new(aws_lc_rs::default_provider()))
        .with_safe_default_protocol_versions()?
        .with_root_certificates(roots)
        .with_no_client_auth();
    tls.alpn_protocols = vec![b"h2".to_vec()];
    let tcp = TcpStream::connect(("127.0.0.1", port(11))).await?;
    let tls = TlsConnector::from(Arc::new(tls))
        .connect(ServerName::try_from("drill.test")?, tcp)
        .await?;
    let (mut sender, connection) = h2::client::handshake(tls).await?;
    tokio::spawn(connection);
    // The large head goes last: it may end the connection.
    for (size, allowed) in [(10 * 1024, true), (20 * 1024, false)] {
        let request = http::Request::get("https://drill.test/")
            .header("x-pad", "a".repeat(size))
            .body(())?;
        let status = async {
            sender = sender.clone().ready().await?;
            let (response, _) = sender.send_request(request, true)?;
            anyhow::Ok(response.await?.status())
        }
        .await;
        if status.as_ref().is_ok_and(|status| *status == 200) != allowed {
            problems.push(format!("HTTP/2 head of {} KiB got {status:?}", size / 1024));
        }
    }
    anyhow::ensure!(problems.is_empty(), "{}", problems.join("; "));
    Ok(())
}
