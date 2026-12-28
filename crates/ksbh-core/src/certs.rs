use ::std::{cmp::Ordering, collections::HashMap, sync::Arc};

use openssl::asn1;

use pingora_core::tls::{
    error::ErrorStack,
    pkey::{PKey, Private},
    x509::X509,
};

use crate::{routing::HostMatch, runtime::SourceId};

#[derive(Debug, thiserror::Error)]
pub enum CertificateError {
    #[error("empty certificate chain")]
    EmptyCertificateChain,
    #[error("cannot read the leaf public key")]
    LeafPublicKey(#[source] ErrorStack),
    #[error("private key does not match the leaf certificate")]
    KeyMismatch,

    #[error("invalid certificate pem")]
    InvalidCertificatePem(#[source] ErrorStack),
    #[error("invalid private key pem")]
    InvalidPrivateKeyPem(#[source] ErrorStack),
    #[error("invalid DNS SAN, cannot be empty")]
    InvalidDnsSANEmpty,
    #[error("invalid DNS SAN, too long")]
    InvalidDnsSANTooLong,
    #[error("invalid DNS SAN, label cannot be empty")]
    InvalidDnsSANEmptyLabel,
    #[error("invalid DNS SAN, label too long")]
    InvalidDnsSANLabelTooLong,
    #[error("invalid wildcard entry")]
    InvalidWildcard,
    #[error("invalid san label")]
    InvalidDnsSANLabel,
    #[error("invalid no dns san")]
    NoDnsSan,
    #[error("leaf certificate is not valid yet")]
    LeafNotBefore,
    #[error("leaf certificate is no longer valid")]
    LeafNotAfter,
    #[error("failed to create openssl time")]
    FailedToCreateAsn1Time(#[source] ErrorStack),
    #[error("failed to compare openssl time")]
    FailedToCompareAsn1Time(#[source] ErrorStack),
    #[error("host binding is invalid")]
    InvalidHostBinding,
}

#[derive(Clone)]
pub enum CertificateMaterial {
    Available {
        private_key_pem: Vec<u8>,
        certificate_chain_pem: Vec<u8>,
    },
    TemporarilyUnavailable,
    ConfirmedAbsent,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct CertificateId {
    pub(crate) source: SourceId,
    name: String,
}

#[derive(Clone)]
pub struct Certificate {
    pub private_key: Arc<PKey<Private>>,
    pub certificate_chain: Arc<[X509]>,
    exact_sans: Arc<[String]>,
    wildcard_sans: Arc<[String]>,
}

#[derive(Clone, Default)]
pub struct Certificates {
    exact_dns_names: HashMap<String, Arc<Certificate>>,
    wildcard_dns_names: HashMap<String, Arc<Certificate>>,
}

#[derive(Clone)]
pub struct CertificateDefinition {
    pub id: CertificateId,
    pub source_order: u64,
    pub hosts: Vec<HostMatch>,
    pub material: CertificateMaterial,
}

impl Certificate {
    pub fn new(private_pem: &[u8], certificate_pem: &[u8]) -> Result<Self, CertificateError> {
        let private_key = PKey::private_key_from_pem(private_pem)
            .map_err(CertificateError::InvalidPrivateKeyPem)?;
        let certificate_chain: Vec<X509> = X509::stack_from_pem(certificate_pem)
            .map_err(CertificateError::InvalidCertificatePem)?;

        if certificate_chain.is_empty() {
            return Err(CertificateError::EmptyCertificateChain);
        }

        let mut exact = Vec::new();
        let mut wildcard = Vec::new();

        if let Some(leaf) = certificate_chain.first() {
            if !private_key.public_eq(
                leaf.public_key()
                    .map_err(CertificateError::LeafPublicKey)?
                    .as_ref(),
            ) {
                return Err(CertificateError::KeyMismatch);
            }

            let current_time = asn1::Asn1Time::days_from_now(0)
                .map_err(CertificateError::FailedToCreateAsn1Time)?;

            if leaf
                .not_before()
                .compare(&current_time)
                .map_err(CertificateError::FailedToCompareAsn1Time)?
                == Ordering::Greater
            {
                return Err(CertificateError::LeafNotBefore);
            }

            if leaf
                .not_after()
                .compare(&current_time)
                .map_err(CertificateError::FailedToCompareAsn1Time)?
                == Ordering::Less
            {
                return Err(CertificateError::LeafNotAfter);
            }

            if let Some(sans) = leaf.subject_alt_names() {
                for san in sans {
                    if let Some(dns_name) = san.dnsname() {
                        let dns_name = dns_name.to_ascii_lowercase();
                        let dns_name = match dns_name.strip_suffix('.') {
                            Some(stripped) => stripped.to_string(),
                            None => dns_name,
                        };

                        if dns_name.is_empty() {
                            return Err(CertificateError::InvalidDnsSANEmpty);
                        }

                        if dns_name.len() > 253 {
                            return Err(CertificateError::InvalidDnsSANTooLong);
                        }

                        if let Some(stripped_dns_name) = dns_name.strip_prefix("*.") {
                            if stripped_dns_name.contains('*') {
                                return Err(CertificateError::InvalidWildcard);
                            }

                            Self::validate_dns_name(stripped_dns_name)?;

                            wildcard.push(stripped_dns_name.to_owned());
                        } else {
                            if dns_name.contains('*') {
                                return Err(CertificateError::InvalidWildcard);
                            }
                            Self::validate_dns_name(&dns_name)?;

                            exact.push(dns_name);
                        }
                    }
                }
            }
        }

        if exact.is_empty() && wildcard.is_empty() {
            return Err(CertificateError::NoDnsSan);
        }

        Ok(Self {
            exact_sans: exact.into(),
            wildcard_sans: wildcard.into(),
            private_key: Arc::new(private_key),
            certificate_chain: certificate_chain.into(),
        })
    }

    pub fn can_serve(&self, host_match: &HostMatch) -> bool {
        match host_match {
            HostMatch::Exact(host) => {
                if self.exact_sans.contains(host) {
                    return true;
                }

                let Some((_, suffix)) = host.split_once('.') else {
                    return false;
                };

                self.wildcard_sans.iter().any(|san| san == suffix)
            }
            HostMatch::Wildcard(suffix) | HostMatch::Suffix(suffix) => {
                self.wildcard_sans.contains(suffix)
            }
            // `Any` binds a certificate to the names it carries, which it always serves.
            HostMatch::Any => true,
        }
    }

    /// The DNS names the certificate carries, as host matches.
    pub fn names(&self) -> impl Iterator<Item = HostMatch> + '_ {
        let exact = self.exact_sans.iter().cloned().map(HostMatch::Exact);
        let wildcard = self.wildcard_sans.iter().cloned().map(HostMatch::Wildcard);

        exact.chain(wildcard)
    }
    fn validate_dns_name(dns_name: &str) -> Result<(), CertificateError> {
        for label in dns_name.split('.') {
            let label = label.as_bytes();

            if label.is_empty() {
                return Err(CertificateError::InvalidDnsSANEmptyLabel);
            }

            if label.len() > 63 {
                return Err(CertificateError::InvalidDnsSANLabelTooLong);
            }

            for (i, b) in label.iter().enumerate() {
                if (i == 0 || i == label.len() - 1) && !b.is_ascii_alphanumeric() {
                    return Err(CertificateError::InvalidDnsSANLabel);
                }
                if !(b.is_ascii_alphanumeric() || *b == b'-') {
                    return Err(CertificateError::InvalidDnsSANLabel);
                }
            }
        }

        Ok(())
    }
}

impl Certificates {
    pub fn new(
        bindings: Vec<(Arc<Certificate>, Vec<HostMatch>)>,
    ) -> Result<Self, CertificateError> {
        let mut exact_dns_names = HashMap::new();
        let mut wildcard_dns_names = HashMap::new();

        for (cert, hosts) in bindings {
            for host in hosts {
                // Uncovered hosts are warned about when the certificate is
                // stored. They are skipped here, not indexed.
                if !cert.can_serve(&host) {
                    continue;
                }

                match host {
                    HostMatch::Exact(name) => {
                        exact_dns_names.entry(name).or_insert(cert.clone());
                    }
                    HostMatch::Wildcard(suffix) | HostMatch::Suffix(suffix) => {
                        wildcard_dns_names.entry(suffix).or_insert(cert.clone());
                    }
                    HostMatch::Any => {
                        return Err(CertificateError::InvalidHostBinding);
                    }
                }
            }
        }

        Ok(Self {
            exact_dns_names,
            wildcard_dns_names,
        })
    }

    /// Returns the certificate for an SNI name. A malformed name is an error;
    /// a well-formed name with no binding is `Ok(None)`.
    pub fn find(&self, sni: &str) -> Result<Option<Arc<Certificate>>, CertificateError> {
        let sni = sni.to_ascii_lowercase();

        let sni = match sni.strip_suffix('.') {
            Some(sni) => sni,
            None => &sni,
        };

        Certificate::validate_dns_name(sni)?;

        Ok(match self.exact_dns_names.get(sni) {
            Some(cert) => Some(cert.clone()),
            None => match sni.split_once('.') {
                Some((_, split_sni)) => self.wildcard_dns_names.get(split_sni).cloned(),
                None => None,
            },
        })
    }
}

impl CertificateId {
    pub fn new(source: SourceId, name: String) -> Self {
        Self { source, name }
    }
}
