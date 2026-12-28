use ::std::{collections::HashMap, sync::Arc};

use crate::{
    certs::{Certificate, CertificateDefinition, CertificateError, CertificateId, Certificates},
    routing::HostMatch,
};

use super::{AcceptedCertificateDefinition, RuntimeStateError, RuntimeStateInner};

impl RuntimeStateInner {
    pub(super) fn resolve_certificates(&self) -> Result<Certificates, CertificateError> {
        // One claim per host and certificate. `Any` claims every name its
        // certificate carries. Explicit hosts come before names taken that way,
        // then older sources first, so an explicit binding always wins.
        let mut claims: Vec<(bool, u64, &CertificateId, &Arc<Certificate>, HostMatch)> = Vec::new();

        for (cert_id, def) in &self.certificate_definitions {
            let Some(cert) = self.certificates.get(cert_id) else {
                continue;
            };

            for host in &def.hosts {
                match host {
                    HostMatch::Any => claims.extend(
                        cert.names()
                            .map(|name| (true, def.source_order, cert_id, cert, name)),
                    ),
                    host if cert.can_serve(host) => {
                        claims.push((false, def.source_order, cert_id, cert, host.clone()));
                    }
                    _ => {}
                }
            }
        }

        claims.sort_by(|left, right| {
            left.0
                .cmp(&right.0)
                .then_with(|| left.1.cmp(&right.1))
                .then_with(|| left.2.cmp(right.2))
        });

        // The first claim on a host wins, matching `Certificates::new`. A later
        // explicit claim is reported here, with the same owner rule the index
        // applies. A name taken from a certificate yields without a warning.
        let mut owners: HashMap<&HostMatch, &CertificateId> = HashMap::new();

        for (derived, _, cert_id, _, host) in &claims {
            match owners.get(host) {
                None => {
                    owners.insert(host, cert_id);
                }
                Some(owner) if **owner == **cert_id || *derived => {}
                Some(owner) if owner.source == cert_id.source => {
                    tracing::warn!(
                        ?host,
                        winner = ?owner,
                        loser = ?cert_id,
                        "duplicate certificate claim within one source; keeping the earlier entry"
                    );
                }
                Some(owner) => {
                    tracing::warn!(
                        ?host,
                        winner = ?owner,
                        loser = ?cert_id,
                        "cross-source certificate conflict; keeping the older source's claim"
                    );
                }
            }
        }

        let bindings = claims
            .iter()
            .map(|(_, _, _, cert, host)| (Arc::clone(cert), vec![host.clone()]))
            .collect();

        Certificates::new(bindings)
    }
}

impl TryFrom<CertificateDefinition> for AcceptedCertificateDefinition {
    type Error = RuntimeStateError;

    fn try_from(value: CertificateDefinition) -> Result<Self, Self::Error> {
        let mut hosts = Vec::new();

        for host in value.hosts {
            hosts.push(host.normalize()?);
        }

        Ok(AcceptedCertificateDefinition {
            source_order: value.source_order,
            hosts,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runtime::SourceId;

    /// A self-signed certificate for `names`, or `None` when generating it fails.
    fn certificate(names: &[&str]) -> Option<Arc<Certificate>> {
        let names = names
            .iter()
            .map(|name| name.to_string())
            .collect::<Vec<_>>();
        let generated = rcgen::generate_simple_self_signed(names).ok()?;
        let certificate = Certificate::new(
            generated.signing_key.serialize_pem().as_bytes(),
            generated.cert.pem().as_bytes(),
        )
        .ok()?;
        Some(Arc::new(certificate))
    }

    fn bind(
        state: &mut RuntimeStateInner,
        source: &str,
        order: u64,
        certificate: &Arc<Certificate>,
        hosts: Vec<HostMatch>,
    ) {
        let id = CertificateId::new(SourceId::new(source.to_string()), "cert".to_string());
        state
            .certificates
            .insert(id.clone(), Arc::clone(certificate));
        state.certificate_definitions.insert(
            id,
            AcceptedCertificateDefinition {
                source_order: order,
                hosts,
            },
        );
    }

    /// The certificate served for `name`, or `None` when there is none or resolving fails.
    fn find(state: &RuntimeStateInner, name: &str) -> Option<Arc<Certificate>> {
        state.resolve_certificates().ok()?.find(name).ok()?
    }

    #[test]
    fn an_any_binding_serves_the_names_in_the_certificate() {
        let mut state = RuntimeStateInner::default();
        let cert = certificate(&["a.example.com", "*.example.org"]);
        assert!(
            cert.is_some(),
            "the test certificate could not be generated"
        );

        if let Some(cert) = &cert {
            bind(&mut state, "gateway", 1, cert, vec![HostMatch::Any]);
        }

        assert!(find(&state, "a.example.com").is_some());
        assert!(find(&state, "shop.example.org").is_some());
        assert!(find(&state, "other.net").is_none());
    }

    #[test]
    fn an_explicit_binding_wins_over_an_older_any_binding() {
        let mut state = RuntimeStateInner::default();
        let implicit = certificate(&["a.example.com"]);
        let explicit = certificate(&["a.example.com"]);
        assert!(implicit.is_some() && explicit.is_some());

        if let Some(cert) = &implicit {
            bind(&mut state, "gateway", 1, cert, vec![HostMatch::Any]);
        }
        if let Some(cert) = &explicit {
            let host = HostMatch::Exact("a.example.com".to_string());
            bind(&mut state, "ingress", 5, cert, vec![host]);
        }

        let found = find(&state, "a.example.com");
        let explicit_won = found
            .zip(explicit)
            .is_some_and(|(found, explicit)| Arc::ptr_eq(&found, &explicit));
        assert!(explicit_won);
    }
}
