use ::std::{collections::HashMap, sync::Arc};

use crate::{
    certs::{CertificateDefinition, CertificateError, CertificateId, Certificates},
    routing::HostMatch,
};

use super::{AcceptedCertificateDefinition, RuntimeStateError, RuntimeStateInner};

impl RuntimeStateInner {
    pub(super) fn resolve_certificates(&self) -> Result<Certificates, CertificateError> {
        let mut certs: Vec<_> = self
            .certificate_definitions
            .iter()
            .filter_map(|(cert_id, def)| {
                self.certificates
                    .get(cert_id)
                    .map(|cert| (cert_id, cert, def))
            })
            .collect();

        certs.sort_by(|(left_id, _, left_def), (right_id, _, right_def)| {
            left_def
                .source_order
                .cmp(&right_def.source_order)
                .then_with(|| left_id.cmp(right_id))
        });

        // The first claim on a host wins, matching `Certificates::new`. A later
        // claim is reported here, with the same owner rule the index applies.
        let mut claims: HashMap<&HostMatch, &CertificateId> = HashMap::new();

        for (cert_id, cert, def) in &certs {
            for host in &def.hosts {
                if !cert.can_serve(host) {
                    continue;
                }

                match claims.get(host) {
                    None => {
                        claims.insert(host, cert_id);
                    }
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
        }

        Certificates::new(
            certs
                .into_iter()
                .map(|(_, cert, def)| (Arc::clone(cert), def.hosts.clone()))
                .collect(),
        )
    }
}

impl TryFrom<CertificateDefinition> for AcceptedCertificateDefinition {
    type Error = RuntimeStateError;

    fn try_from(value: CertificateDefinition) -> Result<Self, Self::Error> {
        let mut hosts = Vec::new();

        for host in value.hosts {
            let host = host.normalize()?;

            if host == HostMatch::Any {
                return Err(CertificateError::InvalidHostBinding.into());
            }

            hosts.push(host);
        }

        Ok(AcceptedCertificateDefinition {
            source_order: value.source_order,
            hosts,
        })
    }
}
