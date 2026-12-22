//! Requests that announce a body and then do not send it. Each one holds a backend connection.

use ::std::{sync::Arc, time::Duration};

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

use super::env::{Env, port};

/// Over HTTP/2: a body that never comes is cut off, and a slow one that keeps moving is not.
pub async fn h2_body() -> anyhow::Result<()> {
    let mut env = Env::new("h2-stalled-body").await?;
    // Answers only once it has read `END`, as a backend that wants the whole body would.
    let listener = TcpListener::bind(("127.0.0.1", port(17))).await?;
    let backend = tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            tokio::spawn(async move {
                let mut received = Vec::new();
                let mut buffer = [0u8; 4096];
                while let Ok(read @ 1..) = stream.read(&mut buffer).await {
                    received.extend_from_slice(buffer.get(..read).unwrap_or_default());
                    if received.windows(3).any(|bytes| bytes == b"END") {
                        let answer = b"HTTP/1.1 200 OK\r\ncontent-length: 2\r\n\r\nok";
                        if stream.write_all(answer).await.is_err() {
                            break;
                        }
                        received.clear();
                    }
                }
            });
        }
    });
    let shell = Shell::new()?;
    shell.change_dir(&env.dir);
    cmd!(shell, "openssl req -x509 -newkey rsa:2048 -nodes -days 1 -addext subjectAltName=DNS:drill.test -addext basicConstraints=critical,CA:FALSE -subj /CN=drill.test -keyout tls.key -out tls.crt").quiet().ignore_stderr().run()?;
    let site = Env::site_on("drill.test", &[], port(17));
    env.start(&json!({
        "certificates": [{ "name": "drill", "hosts": ["drill.test"],
            "certificate-chain": { "file": "tls.crt" }, "private-key": { "file": "tls.key" } }],
        "modules": [], "ingresses": [site],
    }))
    .await?;

    let mut roots = RootCertStore::empty();
    roots.add(CertificateDer::from_pem_file(env.dir.join("tls.crt"))?)?;
    let mut tls = ClientConfig::builder_with_provider(Arc::new(aws_lc_rs::default_provider()))
        .with_safe_default_protocol_versions()?
        .with_root_certificates(roots)
        .with_no_client_auth();
    tls.alpn_protocols = vec![b"h2".to_vec()];
    let connector = TlsConnector::from(Arc::new(tls));

    let mut clients = JoinSet::new();
    for moving in [false, true] {
        let connector = connector.clone();
        clients.spawn(async move {
            let tcp = TcpStream::connect(("127.0.0.1", port(11))).await?;
            let tls = connector
                .connect(ServerName::try_from("drill.test")?, tcp)
                .await?;
            let (mut read, mut write) = tokio::io::split(tls);
            // Preface, empty SETTINGS, then HEADERS for `POST https://drill.test/` on stream 1
            // without END_STREAM.
            write
                .write_all(b"PRI * HTTP/2.0\r\n\r\nSM\r\n\r\n\0\0\0\x04\0\0\0\0\0\0\0\x0f\x01\x04\0\0\0\x01\x83\x87\x84\x41\x0adrill.test")
                .await?;
            write.flush().await?;
            let sender = tokio::spawn(async move {
                if moving {
                    // A byte every 25 seconds for 100 seconds, then the end.
                    for _ in 0..4 {
                        tokio::time::sleep(Duration::from_secs(25)).await;
                        write.write_all(b"\0\0\x01\0\0\0\0\0\x01x").await?;
                        write.flush().await?;
                    }
                    write.write_all(b"\0\0\x03\0\x01\0\0\0\x01END").await?;
                    write.flush().await?;
                }
                // Keeps the write half open until the test is over.
                tokio::time::sleep(Duration::from_secs(600)).await;
                anyhow::Ok(write)
            });

            let started = tokio::time::Instant::now();
            let ended = tokio::time::timeout(Duration::from_secs(150), async {
                loop {
                    let mut head = [0u8; 9];
                    if read.read_exact(&mut head).await.is_err() {
                        return "closed";
                    }
                    let [a, b, c, kind, _, _, _, _, stream] = head;
                    let mut payload = vec![0u8; usize::from(a) << 16 | usize::from(b) << 8 | usize::from(c)];
                    if read.read_exact(&mut payload).await.is_err() {
                        return "closed";
                    }
                    match (kind, stream) {
                        (1, 1) => return "answered",
                        (3, 1) => return "reset",
                        (7, _) => return "closed",
                        _ => {}
                    }
                }
            })
            .await
            .unwrap_or("still open");
            sender.abort();
            anyhow::Ok((moving, ended, started.elapsed()))
        });
    }

    let mut problems = Vec::new();
    while let Some(result) = clients.join_next().await {
        let (moving, ended, after) = result??;
        match (moving, ended) {
            (false, "reset" | "closed") if after > Duration::from_secs(45) => {}
            (true, "answered") if after > Duration::from_secs(95) => {}
            (false, _) => {
                problems.push(format!("a body that never came: {ended} after {after:.0?}"))
            }
            (true, _) => problems.push(format!(
                "a slow upload that kept moving: {ended} after {after:.0?}"
            )),
        }
    }
    backend.abort();
    anyhow::ensure!(problems.is_empty(), "{}", problems.join("; "));
    Ok(())
}

/// One client address cannot hold more than 256 requests open this way.
pub async fn per_client() -> anyhow::Result<()> {
    let mut env = Env::new("open-bodies-per-client").await?;
    let listener = TcpListener::bind(("127.0.0.1", port(17))).await?;
    let backend = tokio::spawn(async move {
        let mut held = Vec::new();
        while let Ok((stream, _)) = listener.accept().await {
            held.push(stream);
        }
    });
    let silent = Env::site_on("silent.test", &[], port(17));
    env.start(&json!({ "certificates": [], "modules": [], "ingresses": [Env::site("a.test", &[]), silent] }))
        .await?;
    env.expect(10, "a.test", "/", "backend user=").await?;

    let request = b"POST / HTTP/1.1\r\nhost: silent.test\r\ncontent-length: 10\r\n\r\n";
    let mut open = Vec::new();
    for _ in 0..256 {
        let mut stream = TcpStream::connect(("127.0.0.1", port(10))).await?;
        stream.write_all(request).await?;
        open.push(stream);
    }
    tokio::time::sleep(Duration::from_secs(3)).await;

    let mut stream = TcpStream::connect(("127.0.0.1", port(10))).await?;
    stream.write_all(request).await?;
    let mut answer = [0u8; 512];
    let read = tokio::time::timeout(Duration::from_secs(10), stream.read(&mut answer))
        .await
        .unwrap_or(Ok(0))?;
    let answer = String::from_utf8_lossy(answer.get(..read).unwrap_or_default());
    anyhow::ensure!(
        answer.starts_with("HTTP/1.1 429"),
        "request 257 with an unfinished body got `{}`",
        answer.lines().next().unwrap_or("nothing")
    );
    env.expect(5, "a.test", "/", "backend user=")
        .await
        .map_err(|error| error.context("requests without a body should be unaffected"))?;

    for (number, held) in open.iter().enumerate() {
        let early = held.try_read(&mut [0u8; 1]);
        anyhow::ensure!(
            early.is_err(),
            "request {number} of 256 was answered instead of held"
        );
    }
    drop(open);
    tokio::time::sleep(Duration::from_secs(2)).await;
    let mut stream = TcpStream::connect(("127.0.0.1", port(10))).await?;
    stream.write_all(request).await?;
    let mut answer = [0u8; 512];
    // Held by the silent backend, so no answer at all is what a free slot looks like.
    let read = tokio::time::timeout(Duration::from_secs(3), stream.read(&mut answer)).await;
    backend.abort();
    anyhow::ensure!(
        !matches!(read, Ok(Ok(read)) if answer.get(..read).is_some_and(|a| a.starts_with(b"HTTP/1.1 429"))),
        "the slots of the closed requests were not given back"
    );
    Ok(())
}

/// A client that stops reading a large response is disconnected instead of being served forever.
pub async fn stops_reading() -> anyhow::Result<()> {
    const SIZE: usize = 64 << 20;
    let mut env = Env::new("client-stops-reading").await?;
    env.vars
        .push(("KSBH__PROXY__CLIENT_WRITE_TIMEOUT", "5s".to_string()));
    let listener = TcpListener::bind(("127.0.0.1", port(17))).await?;
    let backend = tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            tokio::spawn(async move {
                let mut request = [0u8; 1024];
                if stream.read(&mut request).await.unwrap_or(0) == 0 {
                    return;
                }
                let head = format!("HTTP/1.1 200 OK\r\ncontent-length: {SIZE}\r\n\r\n");
                if stream.write_all(head.as_bytes()).await.is_err() {
                    return;
                }
                let chunk = vec![b'x'; 64 * 1024];
                for _ in 0..SIZE / chunk.len() {
                    if stream.write_all(&chunk).await.is_err() {
                        return;
                    }
                }
            });
        }
    });
    let big = Env::site_on("big.test", &[], port(17));
    env.start(&json!({ "certificates": [], "modules": [], "ingresses": [big] }))
        .await?;

    let mut stream = TcpStream::connect(("127.0.0.1", port(10))).await?;
    stream
        .write_all(b"GET / HTTP/1.1\r\nhost: big.test\r\n\r\n")
        .await?;
    let mut status = [0u8; 12];
    stream.read_exact(&mut status).await?;
    anyhow::ensure!(&status == b"HTTP/1.1 200", "the download did not start");
    // Read nothing for longer than the 5s write timeout, then take whatever is left.
    tokio::time::sleep(Duration::from_secs(15)).await;
    let mut received = status.len();
    let mut buffer = vec![0u8; 1 << 20];
    // A client that does read gets all of it, so the cut below is down to not reading.
    let mut reader = TcpStream::connect(("127.0.0.1", port(10))).await?;
    reader
        .write_all(b"GET / HTTP/1.1\r\nhost: big.test\r\nconnection: close\r\n\r\n")
        .await?;
    let mut complete = 0usize;
    while let Ok(Ok(read @ 1..)) =
        tokio::time::timeout(Duration::from_secs(5), reader.read(&mut buffer)).await
    {
        complete += read;
    }
    anyhow::ensure!(
        complete > SIZE,
        "a reading client got only {complete} bytes"
    );
    while let Ok(Ok(read)) =
        tokio::time::timeout(Duration::from_secs(5), stream.read(&mut buffer)).await
    {
        if read == 0 {
            break;
        }
        received += read;
    }
    backend.abort();
    anyhow::ensure!(
        received < SIZE,
        "a client that read nothing for 15s still received all {received} bytes"
    );
    Ok(())
}
