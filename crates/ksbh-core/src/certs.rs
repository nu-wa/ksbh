use ksbh_types::{KsbhBoxError, KsbhMap};

pub type Certificate = (
    crate::KsbhArc<pingora_core::tls::pkey::PKey<pingora_core::tls::pkey::Private>>,
    crate::KsbhArc<crate::KsbhVec<pingora_core::tls::x509::X509>>,
);

#[derive(Debug, Clone)]
pub struct Cert {
    private_key: crate::KsbhArc<pingora_core::tls::pkey::PKey<pingora_core::tls::pkey::Private>>,
    certs: crate::KsbhArc<crate::KsbhVec<pingora_core::tls::x509::X509>>,
    domains: crate::KsbhVec<ksbh_types::KsbhStr>,
    wildcards: crate::KsbhVec<ksbh_types::KsbhStr>,
}

#[derive(Debug)]
pub struct CertsRegistry {
    certs: KsbhMap<ksbh_types::KsbhStr, crate::KsbhArc<Cert>>,
    certs_domains: KsbhMap<crate::KsbhArc<str>, crate::KsbhArc<Cert>>,
}

impl Default for CertsRegistry {
    fn default() -> Self {
        Self {
            certs: KsbhMap::new(),
            certs_domains: KsbhMap::new(),
        }
    }
}

pub fn extract_domains_from_cert(
    certs: &[pingora_core::tls::x509::X509],
) -> (
    crate::KsbhVec<ksbh_types::KsbhStr>,
    crate::KsbhVec<ksbh_types::KsbhStr>,
) {
    let mut wildcards: crate::KsbhVec<ksbh_types::KsbhStr> = crate::KsbhVec::new();
    let mut domains: crate::KsbhVec<ksbh_types::KsbhStr> = crate::KsbhVec::new();

    if let Some(leaf) = certs.first()
        && let Some(sans) = leaf.subject_alt_names()
    {
        for san in sans {
            if let Some(dns_name) = san.dnsname() {
                if dns_name.starts_with("*.") {
                    wildcards.push(ksbh_types::KsbhStr::from(dns_name));
                } else {
                    domains.push(ksbh_types::KsbhStr::from(dns_name));
                }
            }
        }
    }

    (domains, wildcards)
}

impl CertsRegistry {
    pub fn create() -> (
        crate::KsbhArc<dyn crate::traits::CertsRead>,
        crate::KsbhArc<dyn crate::traits::CertsWrite>,
    ) {
        let registry: crate::KsbhArc<CertsRegistry> = crate::KsbhArc::new(CertsRegistry::default());

        let arc = registry.into_inner();
        let read_arc: ::std::sync::Arc<dyn crate::traits::CertsRead> = arc.clone();
        let write_arc: ::std::sync::Arc<dyn crate::traits::CertsWrite> = arc;
        (
            crate::KsbhArc::from(read_arc),
            crate::KsbhArc::from(write_arc),
        )
    }

    async fn add_cert_inner(
        &self,
        name: &str,
        private_key: pingora_core::tls::pkey::PKey<pingora_core::tls::pkey::Private>,
        certs: crate::KsbhVec<pingora_core::tls::x509::X509>,
        domains: crate::KsbhVec<ksbh_types::KsbhStr>,
        wildcards: crate::KsbhVec<ksbh_types::KsbhStr>,
    ) -> Result<(), KsbhBoxError> {
        let cert = crate::KsbhArc::new(Cert {
            private_key: crate::KsbhArc::new(private_key),
            certs: crate::KsbhArc::new(certs),
            domains,
            wildcards,
        });

        self.certs
            .insert(ksbh_types::KsbhStr::from(name), cert.clone());

        for domain in &cert.domains {
            self.certs_domains.insert(
                crate::KsbhArc::from(::std::sync::Arc::from(&**domain)),
                cert.clone(),
            );
        }

        for wildcard in &cert.wildcards {
            if wildcard.len() > 2 {
                let suffix = &(*wildcard)[2..];
                self.certs_domains.insert(
                    crate::KsbhArc::from(::std::sync::Arc::from(suffix)),
                    cert.clone(),
                );
            }
        }

        Ok(())
    }

    fn delete_cert_inner(&self, name: &str) {
        self.certs.remove(&ksbh_types::KsbhStr::from(name));
    }

    async fn get_cert_inner(&self, domain_name: &str) -> Option<Certificate> {
        if let Some(guard) = self
            .certs_domains
            .get(&crate::KsbhArc::from(::std::sync::Arc::from(domain_name)))
        {
            let cert = guard.value();
            return Some((cert.private_key.clone(), cert.certs.clone()));
        }

        if let Some(pos) = domain_name.find('.') {
            let parent = &domain_name[pos + 1..];

            if let Some(guard) = self
                .certs_domains
                .get(&crate::KsbhArc::from(::std::sync::Arc::from(parent)))
            {
                let cert = guard.value();
                return Some((cert.private_key.clone(), cert.certs.clone()));
            }
        }

        let mut best: Option<(crate::KsbhArc<Cert>, usize)> = None;

        for entry in self.certs.iter() {
            let cert = entry.value();

            if cert.domains.iter().any(|domain| &**domain == domain_name) {
                return Some((cert.private_key.clone(), cert.certs.clone()));
            }

            for wc_domain in &cert.wildcards {
                if wc_domain.len() <= 2 {
                    continue;
                }
                let suffix = &(*wc_domain)[2..];
                if domain_name.ends_with(suffix) && domain_name.len() > suffix.len() {
                    match &best {
                        Some((_, best_len)) if *best_len >= suffix.len() => {}
                        _ => best = Some((cert.clone(), suffix.len())),
                    }
                }
            }
        }

        best.map(|(c, _)| (c.private_key.clone(), c.certs.clone()))
    }
}

#[async_trait::async_trait]
impl crate::traits::CertsRead for CertsRegistry {
    async fn get_cert(&self, name: &str) -> Option<Certificate> {
        self.get_cert_inner(name).await
    }
}

#[async_trait::async_trait]
impl crate::traits::CertsWrite for CertsRegistry {
    async fn add_cert(
        &self,
        name: &str,
        private_key: pingora_core::tls::pkey::PKey<pingora_core::tls::pkey::Private>,
        certs: crate::KsbhVec<pingora_core::tls::x509::X509>,
        domains: crate::KsbhVec<ksbh_types::KsbhStr>,
        wildcards: crate::KsbhVec<ksbh_types::KsbhStr>,
    ) -> Result<(), KsbhBoxError> {
        self.add_cert_inner(name, private_key, certs, domains, wildcards)
            .await
    }

    fn delete_cert(&self, name: &str) {
        self.delete_cert_inner(name);
    }
}

/// Loads a PEM-encoded cert chain + private key into the certs registry.
///
/// `name` is the identifier under which the cert will be registered (typically
/// the ingress name in the file provider or the secret name in the kubernetes
/// provider). `cert_pem` and `key_pem` are the raw PEM bytes.
///
/// Returns an error if the key or cert chain cannot be parsed, or if the
/// certificate chain contains no DNS SANs.
pub async fn load_pem_into_registry(
    certs_writer: &dyn crate::traits::CertsWrite,
    name: &str,
    cert_pem: &[u8],
    key_pem: &[u8],
) -> Result<(), KsbhBoxError> {
    let private_key =
        pingora_core::tls::pkey::PKey::private_key_from_pem(key_pem).map_err(KsbhBoxError::new)?;

    let cert_chain: crate::KsbhVec<pingora_core::tls::x509::X509> =
        pingora_core::tls::x509::X509::stack_from_pem(cert_pem)
            .map_err(KsbhBoxError::new)?
            .into();

    let (domains, wildcards) = extract_domains_from_cert(&cert_chain);
    if domains.is_empty() && wildcards.is_empty() {
        return Err(KsbhBoxError::new(::std::io::Error::new(
            ::std::io::ErrorKind::Other,
            "No SAN DNS names",
        )));
    }

    certs_writer
        .add_cert(name, private_key, cert_chain, domains, wildcards)
        .await?;

    tracing::info!("added cert for {}", name);

    Ok(())
}
