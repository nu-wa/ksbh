//! S7 — TLS cert rotation.
//!
//! Stack: `tests/kind/stacks/cert-rotation/`. Harness: `tests::stack::TestStack`.
//!
//! The contract under test: when the TLS Secret referenced by an Ingress
//! is rotated, ksbh serves the new certificate within a few seconds —
//! no ksbh pod restart, no manual cert reload, no observability gap.
//!
//! The stack ships with an empty placeholder Secret (the Ingress won't
//! reconcile until the Secret is valid). The test generates two distinct
//! self-signed certs with `rcgen` (already a dev-dep of the `tests`
//! crate), pushes cert A via `stack.upsert_tls_secret`, captures the
//! served fingerprint, then rotates to cert B and asserts the served
//! fingerprint changes (i.e. ksbh picked up the new Secret).

#![cfg(test)]

use ::std::time::Duration;

use tests::stack::TestStack;

const CERT_ROTATION_HOST: &str = "cert-rotation.test.local";
const CERT_ROTATION_SECRET: &str = "cert-rotation-tls-cert";

fn generate_self_signed() -> (String, String) {
    let cert = rcgen::generate_simple_self_signed(vec![CERT_ROTATION_HOST.to_string()])
        .expect("failed to generate self-signed cert");
    let cert_pem = cert.cert.pem();
    let key_pem = cert.key_pair.serialize_pem();
    (cert_pem, key_pem)
}

async fn wait_for_cert_change(stack: &TestStack, host: &str, initial: &str) -> String {
    let start = tokio::time::Instant::now();
    let mut current = initial.to_string();
    while start.elapsed() < Duration::from_secs(30) {
        let candidate = stack.served_cert_sha256(host, None).await;
        if candidate != current {
            return candidate;
        }
        current = candidate;
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    panic!("ksbh did not rotate cert for {host} within 30s; still serving {current}");
}

#[tokio::test]
#[ignore = "requires local kind e2e environment with S7 stack (mise run e2e)"]
async fn tls_secret_rotation_serves_new_cert_within_few_seconds() {
    let stack = TestStack::for_stack("cert-rotation").await;

    let result: ::std::result::Result<(), String> = async {
        // Push cert A.
        let (cert_a_pem, key_a_pem) = generate_self_signed();
        stack
            .upsert_tls_secret(CERT_ROTATION_SECRET, &cert_a_pem, &key_a_pem)
            .await;

        // Wait for ksbh to serve *some* cert (the helper panics if the
        // handshake never returns a PEM).
        let fp_a = stack.served_cert_sha256(CERT_ROTATION_HOST, None).await;

        // Generate cert B (distinct keypair) and rotate the Secret.
        // A short sleep ensures B's notBefore is strictly after A's.
        tokio::time::sleep(Duration::from_millis(1100)).await;
        let (cert_b_pem, key_b_pem) = generate_self_signed();
        assert_ne!(
            cert_a_pem, cert_b_pem,
            "rcgen produced two identical certs; rotation test invalid"
        );
        stack
            .upsert_tls_secret(CERT_ROTATION_SECRET, &cert_b_pem, &key_b_pem)
            .await;

        // Wait for ksbh to converge on cert B.
        let fp_b = wait_for_cert_change(&stack, CERT_ROTATION_HOST, &fp_a).await;

        assert_ne!(
            fp_a, fp_b,
            "expected ksbh to serve a different cert after Secret rotation, but fingerprint is still {fp_a}"
        );

        Ok(())
    }
    .await;
    stack.teardown().await;
    result.unwrap();
}
