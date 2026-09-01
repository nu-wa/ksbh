use ::std::sync::Arc;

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

#[async_trait::async_trait]
impl pingora::listeners::TlsAccept for DynamicTLS {
    async fn certificate_callback(&self, ssl: &mut pingora::tls::ssl::SslRef) {
        ssl.set_security_level(1);

        let sni = ssl
            .servername(pingora::tls::ssl::NameType::HOST_NAME)
            .map(|s| s.to_string());
        let cert: Option<Arc<Certificate>> = match sni.as_ref() {
            Some(s) => self.snapshot.load_full().certificates.find(s).await,
            None => None,
        };

        let cert: &Certificate = match cert {
            Some(cert) => &cert,
            None => &self.fallback,
        };

        let private_key = cert.private_key.as_ref();
        let cert_chain = cert.certificate_chain.as_ref();

        let sni_str = sni.as_deref().unwrap_or("unknown/no-sni");

        if let Some(leaf) = cert_chain.first()
            && let Err(e) = pingora::tls::ext::ssl_use_certificate(ssl, leaf)
        {
            tracing::error!(
                "There was an error setting leaf certificate for {}, '{}'",
                sni_str,
                e
            );
            return;
        }

        if let Err(e) = pingora::tls::ext::ssl_use_private_key(ssl, private_key) {
            tracing::error!(
                "There was an error setting certificate for {}, '{}'",
                sni_str,
                e
            );
            return;
        }

        for intermediate in cert_chain.iter().skip(1) {
            if let Err(e) = ssl.add_chain_cert(intermediate.clone()) {
                tracing::error!(
                    "There was an error setting intermediate certificate for {}, '{}'",
                    sni_str,
                    e
                );
                return;
            };
        }
    }
}
