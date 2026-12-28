use ::std::collections::BTreeMap;

use k8s_openapi::api::core::v1::Secret;
use ksbh_core::certs::CertificateMaterial;

/// Reads the certificate in a TLS Secret. A Secret confirmed absent yields
/// `ConfirmedAbsent`, which removes its certificate. A Secret that was not read
/// or is invalid yields `TemporarilyUnavailable`, which keeps any prior valid
/// certificate.
pub(in crate::provider) fn certificate_material(
    secret_name: &str,
    secrets: &BTreeMap<String, Option<Secret>>,
) -> CertificateMaterial {
    match secrets.get(secret_name) {
        // Not fetched in this reconcile: keep any prior valid certificate.
        None => {
            tracing::warn!(secret = %secret_name, "TLS Secret was not read");
            CertificateMaterial::TemporarilyUnavailable
        }
        // Fetched and confirmed absent: the prior certificate is removed.
        Some(None) => {
            tracing::warn!(secret = %secret_name, "TLS Secret does not exist");
            CertificateMaterial::ConfirmedAbsent
        }
        Some(Some(secret)) if secret.type_.as_deref() != Some("kubernetes.io/tls") => {
            tracing::warn!(secret = %secret_name, "TLS Secret has the wrong type");
            CertificateMaterial::TemporarilyUnavailable
        }
        Some(Some(secret)) => {
            let pair = secret
                .data
                .as_ref()
                .and_then(|data| Some((data.get("tls.crt")?, data.get("tls.key")?)));

            match pair {
                Some((certificate, key)) => CertificateMaterial::Available {
                    certificate_chain_pem: certificate.0.clone(),
                    private_key_pem: key.0.clone(),
                },
                None => {
                    tracing::warn!(
                        secret = %secret_name,
                        "TLS Secret is missing tls.crt or tls.key"
                    );
                    CertificateMaterial::TemporarilyUnavailable
                }
            }
        }
    }
}
