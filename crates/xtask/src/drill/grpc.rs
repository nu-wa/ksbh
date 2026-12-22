//! A backend marked as HTTP/2: the request reaches it as a stream with `te: trailers`, may be
//! silent for longer than the HTTP/2 body deadline, and the trailers come back. Without the
//! backend, a gRPC client is told so in a trailers-only response.

use ::std::{future::poll_fn, sync::Arc, time::Duration};

use bytes::Bytes;
use http::{HeaderMap, HeaderValue, Request, Response};
use serde_json::json;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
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

pub async fn http2_backend() -> anyhow::Result<()> {
    let listener = TcpListener::bind(("127.0.0.1", port(14))).await?;
    // Answers nothing until the request is complete, then echoes it with trailers.
    let backend = tokio::spawn(async move {
        // Dropped with this task, so stopping the backend closes its connections too.
        let mut connections = JoinSet::new();
        while let Ok((stream, _)) = listener.accept().await {
            connections.spawn(async move {
                // Health probes connect and leave without speaking.
                let Ok(mut connection) = h2::server::handshake(stream).await else {
                    return;
                };
                while let Some(Ok((request, mut respond))) = connection.accept().await {
                    tokio::spawn(async move {
                        let te = request.headers().get("te").cloned();
                        let mut body = request.into_body();
                        let mut received = Vec::new();
                        while let Some(chunk) = body.data().await {
                            let chunk = chunk?;
                            body.flow_control().release_capacity(chunk.len())?;
                            received.extend_from_slice(&chunk);
                        }
                        let response = Response::builder()
                            .header("content-type", "application/grpc")
                            .body(())?;
                        let mut send = respond.send_response(response, false)?;
                        send.send_data(received.into(), false)?;
                        let mut trailers = HeaderMap::new();
                        trailers.insert("grpc-status", HeaderValue::from_static("0"));
                        trailers.insert(
                            "x-backend-saw-te",
                            te.unwrap_or(HeaderValue::from_static("nothing")),
                        );
                        send.send_trailers(trailers)?;
                        anyhow::Ok(())
                    });
                }
            });
        }
    });

    let mut env = Env::new("http2-backend").await?;
    let shell = Shell::new()?;
    shell.change_dir(&env.dir);
    cmd!(shell, "openssl req -x509 -newkey rsa:2048 -nodes -days 1 -addext subjectAltName=DNS:drill.test -addext basicConstraints=critical,CA:FALSE -subj /CN=drill.test -keyout tls.key -out tls.crt").quiet().ignore_stderr().run()?;
    env.start(&json!({
        "certificates": [{ "name": "drill", "hosts": ["drill.test"],
            "certificate-chain": { "file": "tls.crt" }, "private-key": { "file": "tls.key" } }],
        "modules": [],
        "ingresses": [{ "name": "grpc", "host": "drill.test", "paths": [{
            "path": "/", "type": "prefix",
            "target": { "service": { "host": "127.0.0.1", "port": port(14), "protocol": "h2c" } },
        }]}],
    }))
    .await?;

    let mut roots = RootCertStore::empty();
    roots.add(CertificateDer::from_pem_file(env.dir.join("tls.crt"))?)?;
    let mut tls = ClientConfig::builder_with_provider(Arc::new(aws_lc_rs::default_provider()))
        .with_safe_default_protocol_versions()?
        .with_root_certificates(roots)
        .with_no_client_auth();
    tls.alpn_protocols = vec![b"h2".to_vec()];
    let tcp = TcpStream::connect(("127.0.0.1", port(11))).await?;
    let stream = TlsConnector::from(Arc::new(tls))
        .connect(ServerName::try_from("drill.test")?, tcp)
        .await?;
    let (client, connection) = h2::client::handshake(stream).await?;
    let driver = tokio::spawn(connection);
    let request = || {
        Request::post("https://drill.test/test.Service/Call")
            .header("content-type", "application/grpc")
            .header("te", "trailers")
            .body(())
    };

    let mut client = client.ready().await?;
    let (response, mut upload) = client.send_request(request()?, false)?;
    upload.send_data(Bytes::from_static(b"before "), false)?;
    tokio::time::sleep(Duration::from_secs(65)).await;
    upload
        .send_data(Bytes::from_static(b"after"), true)
        .map_err(|error| anyhow::anyhow!("the stream did not survive 65s of silence: {error}"))?;
    let response = tokio::time::timeout(Duration::from_secs(10), response).await??;
    anyhow::ensure!(response.status() == 200, "answered {}", response.status());
    let mut body = response.into_body();
    let mut received = Vec::new();
    while let Some(chunk) = body.data().await {
        received.extend_from_slice(&chunk?);
    }
    anyhow::ensure!(
        received == b"before after",
        "the backend echoed {:?}",
        String::from_utf8_lossy(&received)
    );
    let Some(trailers) = poll_fn(|context| body.poll_trailers(context)).await? else {
        anyhow::bail!("the backend's trailers did not arrive");
    };
    anyhow::ensure!(
        trailers
            .get("grpc-status")
            .is_some_and(|value| value == "0"),
        "trailers: {trailers:?}"
    );
    anyhow::ensure!(
        trailers
            .get("x-backend-saw-te")
            .is_some_and(|value| value == "trailers"),
        "`te: trailers` did not reach the backend: {trailers:?}"
    );

    backend.abort();
    tokio::time::sleep(Duration::from_secs(1)).await;
    let mut client = client.ready().await?;
    let (response, mut upload) = client.send_request(request()?, false)?;
    upload.send_data(Bytes::new(), true)?;
    let response = tokio::time::timeout(Duration::from_secs(10), response).await??;
    anyhow::ensure!(
        response.status() == 200
            && response
                .headers()
                .get("grpc-status")
                .is_some_and(|value| value == "14"),
        "without a backend: {} {:?}",
        response.status(),
        response.headers()
    );
    anyhow::ensure!(
        response.body().is_end_stream(),
        "without a backend, the headers did not end the stream"
    );
    driver.abort();
    Ok(())
}

/// KSBH answers a gRPC request with `200` and a `grpc-status`. Any client can claim to speak gRPC,
/// so what is scored, logged and counted has to be the status from before that.
pub async fn status_is_recorded() -> anyhow::Result<()> {
    let mut env = Env::new("grpc-status-is-recorded").await?;
    env.start(&json!({
        "certificates": [], "modules": [], "ingresses": [Env::site("a.test", &[])],
    }))
    .await?;

    let response = get(
        "nothere.test",
        "/.env",
        "content-type: application/grpc\r\n",
    )
    .await?;
    anyhow::ensure!(
        response.starts_with("HTTP/1.1 200") && response.contains("grpc-status: 12"),
        "expected a gRPC answer for an unknown host, got:\n{response}"
    );
    // The request is recorded after the response is written.
    tokio::time::sleep(Duration::from_secs(1)).await;

    let mut stream = TcpStream::connect(("127.0.0.1", port(12))).await?;
    stream
        .write_all(b"GET /metrics HTTP/1.1\r\nhost: localhost\r\nconnection: close\r\n\r\n")
        .await?;
    let mut metrics = Vec::new();
    let mut chunk = [0u8; 8192];
    while let Ok(Ok(read @ 1..)) =
        tokio::time::timeout(Duration::from_secs(3), stream.read(&mut chunk)).await
    {
        metrics.extend_from_slice(chunk.get(..read).unwrap_or_default());
    }
    let metrics = String::from_utf8_lossy(&metrics);
    let recorded: Vec<_> = metrics
        .lines()
        .filter(|line| line.starts_with("ksbh_http_requests_total{"))
        .collect();
    anyhow::ensure!(
        matches!(recorded.as_slice(), [line] if line.contains(r#"status="404""#)),
        "a 404 answered as gRPC was recorded as:\n{}",
        recorded.join("\n")
    );
    Ok(())
}

/// `h2` means HTTP/2 over TLS. Without TLS configured, the backend must not be spoken to at all:
/// the alternative is sending in plaintext what the operator expects to be encrypted.
pub async fn h2_without_tls() -> anyhow::Result<()> {
    let mut env = Env::new("h2-without-tls").await?;
    env.start(&json!({
        "certificates": [], "modules": [],
        "ingresses": [{ "name": "a", "host": "a.test", "paths": [{
            "path": "/", "type": "prefix",
            "target": { "service": { "host": "127.0.0.1", "port": port(13), "protocol": "h2" } },
        }]}],
    }))
    .await?;

    env.received.lock().await.clear();
    let response = get("a.test", "/", "authorization: secret\r\n").await?;
    let received = env.received.lock().await;
    anyhow::ensure!(
        received.is_empty(),
        "KSBH connected in plaintext and sent {} bytes",
        received.len()
    );
    anyhow::ensure!(
        response.starts_with("HTTP/1.1 503"),
        "expected a 503, got `{}`",
        response.lines().next().unwrap_or("nothing")
    );
    Ok(())
}
