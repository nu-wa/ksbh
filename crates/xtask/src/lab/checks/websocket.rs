//! A WebSocket through KSBH, against go-httpbin's echo endpoint.

use ::std::{
    io::{Read, Write},
    net::TcpStream,
    sync::Arc,
    time::Duration,
};

use tokio_rustls::rustls::{
    ClientConfig, ClientConnection, RootCertStore, StreamOwned,
    crypto::aws_lc_rs,
    pki_types::{CertificateDer, ServerName, pem::PemObject},
};

use crate::lab::{Check, HTTPS_PORT};

const HOST: &str = "httpbin.lab.localhost";

pub fn checks() -> Vec<Check> {
    vec![Check {
        name: "httpbin/websocket",
        known: None,
        run: |lab| {
            let mut roots = RootCertStore::empty();
            roots.add(CertificateDer::from_pem_file(lab.dir.join("ca.crt"))?)?;
            let mut config =
                ClientConfig::builder_with_provider(Arc::new(aws_lc_rs::default_provider()))
                    .with_safe_default_protocol_versions()?
                    .with_root_certificates(roots)
                    .with_no_client_auth();
            config.alpn_protocols = vec![b"http/1.1".to_vec()];
            let socket = TcpStream::connect(("127.0.0.1", HTTPS_PORT))?;
            socket.set_read_timeout(Some(Duration::from_secs(10)))?;
            let client = ClientConnection::new(Arc::new(config), ServerName::try_from(HOST)?)?;
            let mut stream = StreamOwned::new(client, socket);
            write!(
                stream,
                "GET /websocket/echo HTTP/1.1\r\nhost: {HOST}\r\nupgrade: websocket\r\nconnection: upgrade\r\nsec-websocket-key: dGhlIHNhbXBsZSBub25jZQ==\r\nsec-websocket-version: 13\r\n\r\n"
            )?;
            let mut head = Vec::new();
            while !head.ends_with(b"\r\n\r\n") {
                let mut byte = [0];
                stream.read_exact(&mut byte)?;
                head.extend(byte);
            }
            anyhow::ensure!(
                head.starts_with(b"HTTP/1.1 101"),
                "handshake answered: {}",
                String::from_utf8_lossy(&head)
            );
            for round in 0..50 {
                let message = format!("message {round:03}");
                // A masked text frame; with a zero mask the payload is sent as is.
                let mut frame = vec![0x81, 0x80 | u8::try_from(message.len())?, 0, 0, 0, 0];
                frame.extend(message.as_bytes());
                stream.write_all(&frame)?;
                let mut echoed = vec![0; 2 + message.len()];
                stream.read_exact(&mut echoed)?;
                anyhow::ensure!(
                    echoed.ends_with(message.as_bytes()),
                    "sent {message:?}, got {:?}",
                    String::from_utf8_lossy(&echoed)
                );
            }
            Ok(())
        },
    }]
}
