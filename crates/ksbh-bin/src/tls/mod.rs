pub(crate) mod ja4;
use ksbh_core::{certs::Certificate, runtime::Snapshot};
pub struct DynamicTLS {
    snapshot: Snapshot,
    fallback: Certificate,
}

impl DynamicTLS {
    pub fn new(snapshot: Snapshot, fallback: Certificate) -> Self {
        Self { snapshot, fallback }
    }
}

/// Sets the leaf, key, and intermediates on the handshake. Returns `false`
/// when OpenSSL rejects any part, so the caller can try another certificate.
fn apply_certificate(ssl: &mut pingora::tls::ssl::SslRef, cert: &Certificate) -> bool {
    let Some(leaf) = cert.certificate_chain.first() else {
        return false;
    };

    if let Err(error) = pingora::tls::ext::ssl_use_certificate(ssl, leaf) {
        tracing::error!(?error, "failed to set leaf certificate");
        return false;
    }

    if let Err(error) = pingora::tls::ext::ssl_use_private_key(ssl, cert.private_key.as_ref()) {
        tracing::error!(?error, "failed to set private key");
        return false;
    }

    for intermediate in cert.certificate_chain.iter().skip(1) {
        if let Err(error) = ssl.add_chain_cert(intermediate.clone()) {
            tracing::error!(?error, "failed to set intermediate certificate");
            return false;
        }
    }

    true
}

#[async_trait::async_trait]
impl pingora::listeners::TlsAccept for DynamicTLS {
    async fn certificate_callback(&self, ssl: &mut pingora::tls::ssl::SslRef) {
        let sni = ssl
            .servername(pingora::tls::ssl::NameType::HOST_NAME)
            .map(|s| s.to_string());

        let snapshot = self.snapshot.load_full();

        let selected = match sni.as_deref().map(|name| snapshot.certificates.find(name)) {
            None => None,
            Some(Ok(cert)) => cert,
            Some(Err(error)) => {
                // Leaving no certificate set makes the handshake fail.
                tracing::warn!(?error, "rejecting handshake with malformed SNI");
                return;
            }
        };

        if let Some(cert) = selected
            && apply_certificate(ssl, &cert)
        {
            return;
        }

        if !apply_certificate(ssl, &self.fallback) {
            tracing::error!("fallback certificate could not be applied, failing handshake");
        }
    }
}
