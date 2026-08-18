use ::std::sync::Arc;

use serde::Deserialize;

use super::{ConfigSecretVariable, ConfigurationError};

#[derive(Debug, Clone, Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
pub struct TLSConfig {
    pub fallback: Option<DefaultTlsIdentityConfig>,
}

#[derive(Debug, Clone, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DefaultTlsIdentityConfig {
    pub certificate_chain: ConfigSecretVariable,
    pub private_key: ConfigSecretVariable,
}

#[derive(Clone)]
pub struct ResolvedTLSConfig {
    pub fallback: crate::certs::Certificate,
}

impl ResolvedTLSConfig {
    pub fn generate_default_cert() -> Result<Self, ConfigurationError> {
        let generated = rcgen::generate_simple_self_signed(vec![
            "localhost".to_string(),
            "ksbh.local".to_string(),
        ])
        .map_err(|error| ConfigurationError::InvalidValue {
            key: "tls.fallback",
            message: format!("failed to generate self-signed certificate: {error}"),
        })?;

        let certificate_pem = generated.cert.pem();
        let private_key_pem = generated.signing_key.serialize_pem();

        let private_key =
            pingora_core::tls::pkey::PKey::private_key_from_pem(private_key_pem.as_bytes())
                .map_err(|error| ConfigurationError::InvalidValue {
                    key: "tls.fallback",
                    message: format!("failed to generate self-signed certificate: {error}"),
                })?;

        let leafs = pingora_core::tls::x509::X509::stack_from_pem(certificate_pem.as_bytes())
            .map_err(|error| ConfigurationError::InvalidValue {
                key: "tls.fallback",
                message: format!("failed to generate self-signed certificate: {error}"),
            })?;

        let Some(leaf_cert) = leafs.first() else {
            return Err(ConfigurationError::InvalidValue {
                key: "tls.fallback.certificate_chain",
                message: "must contain at least one certificate".to_string(),
            });
        };

        let public_key =
            leaf_cert
                .public_key()
                .map_err(|error| ConfigurationError::InvalidValue {
                    key: "tls.fallback.certificate_chain",
                    message: error.to_string(),
                })?;

        if !public_key.public_eq(&private_key) {
            return Err(ConfigurationError::InvalidValue {
                key: "tls.fallback",
                message: "private key does not match the leaf certificate".to_string(),
            });
        }

        Ok(Self {
            fallback: (Arc::new(private_key), Arc::new(Vec::from(leafs))),
        })
    }
}
