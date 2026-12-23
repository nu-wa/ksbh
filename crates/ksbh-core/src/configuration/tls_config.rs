use openssl::ssl::{SslContextBuilder, SslMethod, SslVersion};
use serde::Deserialize;

use super::{ConfigSecretVariable, ConfigurationError};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Deserialize, Default)]
#[serde(try_from = "String")]
pub enum TlsVersion {
    Tls10,
    Tls11,
    #[default]
    Tls12,
    Tls13,
}

impl TlsVersion {
    pub fn ssl_version(self) -> SslVersion {
        match self {
            Self::Tls10 => SslVersion::TLS1,
            Self::Tls11 => SslVersion::TLS1_1,
            Self::Tls12 => SslVersion::TLS1_2,
            Self::Tls13 => SslVersion::TLS1_3,
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct TLSConfig {
    pub fallback: Option<DefaultTlsIdentityConfig>,
    pub minimum_version: TlsVersion,
    pub http2: bool,
    pub cipher_list: Option<String>,
    pub cipher_suites: Option<String>,
}

impl Default for TLSConfig {
    fn default() -> Self {
        Self {
            fallback: None,
            minimum_version: TlsVersion::default(),
            http2: true,
            cipher_list: None,
            cipher_suites: None,
        }
    }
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
    pub minimum_version: TlsVersion,
    pub http2: bool,
    pub cipher_list: Option<String>,
    pub cipher_suites: Option<String>,
}

impl TLSConfig {
    /// Checks the protocol settings against the linked TLS library, then
    /// resolves them with the fallback certificate.
    pub fn resolve(
        self,
        fallback: crate::certs::Certificate,
    ) -> Result<ResolvedTLSConfig, ConfigurationError> {
        let invalid = |message: String| ConfigurationError::InvalidValue {
            key: "tls",
            message,
        };

        if self.http2 && self.minimum_version < TlsVersion::Tls12 {
            return Err(invalid(
                "tls.http2 requires tls.minimum_version of 1.2 or newer".to_string(),
            ));
        }

        let mut builder = SslContextBuilder::new(SslMethod::tls_server())
            .map_err(|error| invalid(format!("failed to create TLS context: {error}")))?;

        builder
            .set_min_proto_version(Some(self.minimum_version.ssl_version()))
            .map_err(|error| invalid(format!("unsupported tls.minimum_version: {error}")))?;

        if let Some(cipher_list) = &self.cipher_list {
            builder
                .set_cipher_list(cipher_list)
                .map_err(|error| invalid(format!("invalid tls.cipher_list: {error}")))?;
        }

        if let Some(cipher_suites) = &self.cipher_suites {
            builder
                .set_ciphersuites(cipher_suites)
                .map_err(|error| invalid(format!("invalid tls.cipher_suites: {error}")))?;
        }

        Ok(ResolvedTLSConfig {
            fallback,
            minimum_version: self.minimum_version,
            http2: self.http2,
            cipher_list: self.cipher_list,
            cipher_suites: self.cipher_suites,
        })
    }
}

impl ResolvedTLSConfig {
    pub fn generate_default_cert() -> Result<crate::certs::Certificate, ConfigurationError> {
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

        crate::certs::Certificate::new(private_key_pem.as_bytes(), certificate_pem.as_bytes())
            .map_err(|error| ConfigurationError::InvalidValue {
                key: "tls.fallback",
                message: error.to_string(),
            })
    }
}

/// From text, because an environment variable such as `1.3` arrives as a number.
impl TryFrom<String> for TlsVersion {
    type Error = String;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        match value.as_str() {
            "1" | "1.0" => Ok(Self::Tls10),
            "1.1" => Ok(Self::Tls11),
            "1.2" => Ok(Self::Tls12),
            "1.3" => Ok(Self::Tls13),
            _ => Err(format!("`{value}` is not a TLS version from 1.0 to 1.3")),
        }
    }
}
