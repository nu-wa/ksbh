//! End-to-end TLS handshake test against a ksbh binary spawned via the
//! file config provider. No docker, no kind — runs the binary directly.
//!
//! Verifies that a real TLS handshake completes against the HTTPS listener
//! spawned by `BinaryFixture`, using file-provider TLS material from the YAML
//! config itself. The test connects to `https://bench.example:<port>/` with
//! DNS overridden to `127.0.0.1`, so the URL host drives SNI and certificate
//! verification instead of a localhost URL plus `Host` header.

use std::time::Duration;

use tests::binary::BinaryFixture;

const ROUTING_YAML: &str = r#"
ingresses:
  - name: bench
    host: bench.example
    tls:
      cert_file: {cert_file}
      key_file: {key_file}
    paths:
      - path: /
        type: prefix
        backend: static
"#;

#[tokio::test(flavor = "multi_thread")]
async fn tls_handshake_via_file_provider_succeeds(
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let temp_dir = tempfile::Builder::new()
        .prefix("ksbh-tls-file-provider-")
        .tempdir_in("/private/tmp")?;
    let cert_path = temp_dir.path().join("bench.example.crt");
    let key_path = temp_dir.path().join("bench.example.key");
    tests::binary::write_self_signed_tls_files(&cert_path, &key_path, &["bench.example"])?;

    let routing_yaml = ROUTING_YAML
        .replace("{cert_file}", &cert_path.display().to_string())
        .replace("{key_file}", &key_path.display().to_string());

    let mut fixture = BinaryFixture::new("tls-file-provider", &routing_yaml)
        .expect("failed to create binary fixture");
    fixture.start().expect("failed to start ksbh binary");

    let client = tests::binary::build_https_client_with_resolve_and_root(
        "bench.example",
        std::net::SocketAddr::from(([127, 0, 0, 1], fixture.https_port())),
        &cert_path,
    )?;
    let url = format!("https://bench.example:{}/", fixture.https_port());

    // Primary assertion: a TLS handshake to the HTTPS port completes using
    // the bench.example certificate from the file provider config.
    let resp = tokio::time::timeout(
        Duration::from_secs(15),
        tests::binary::wait_for_response(&client, &url, "/"),
    )
    .await
    .map_err(|_| -> Box<dyn std::error::Error + Send + Sync> {
        format!(
            "TLS handshake to {} timed out\nlogs:\n{}",
            url,
            fixture.logs()
        )
        .into()
    })?
    .map_err(|error| -> Box<dyn std::error::Error + Send + Sync> {
        format!(
            "TLS handshake to {} failed: {error}\nlogs:\n{}",
            url,
            fixture.logs()
        )
        .into()
    })?;
    let _status = resp.status();

    Ok(())
}
