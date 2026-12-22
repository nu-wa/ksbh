use ::std::collections::BTreeMap;

use k8s_openapi::api::{core::v1::Secret, networking::v1::IngressTLS};
use ksbh_core::{
    certs::{CertificateDefinition, CertificateId, CertificateMaterial},
    routing::HostMatch,
    runtime::SourceId,
};

use super::normalize_host;

/// Builds certificate definitions from an Ingress's TLS entries. A host is bound
/// to a certificate only when it also appears in an Ingress rule. A Secret
/// confirmed absent yields `ConfirmedAbsent`, which removes its certificate. An
/// invalid Secret yields `TemporarilyUnavailable`, which keeps any prior valid
/// certificate. Both fall back to the default certificate when none is left.
pub(super) fn certificate_definitions(
    source: &SourceId,
    order: u64,
    tls_entries: &[IngressTLS],
    rule_hosts: &[String],
    secrets: &BTreeMap<String, Option<Secret>>,
) -> Vec<CertificateDefinition> {
    let mut hosts_by_secret: BTreeMap<String, Vec<HostMatch>> = BTreeMap::new();

    for entry in tls_entries {
        let Some(secret_name) = entry.secret_name.as_deref() else {
            tracing::warn!("ignoring Ingress TLS entry without secretName");
            continue;
        };

        for raw_host in entry.hosts.as_deref().unwrap_or_default() {
            let host = normalize_host(raw_host);

            if !rule_hosts.contains(&host) {
                tracing::warn!(
                    secret = %secret_name,
                    tls_host = %host,
                    "TLS host does not match an Ingress rule host; omitted"
                );
                continue;
            }

            let host_match = if host.starts_with("*.") {
                HostMatch::Wildcard(host)
            } else {
                HostMatch::Exact(host)
            };

            let hosts = hosts_by_secret.entry(secret_name.to_string()).or_default();

            if !hosts.contains(&host_match) {
                hosts.push(host_match);
            }
        }
    }

    let mut definitions = Vec::with_capacity(hosts_by_secret.len());

    for (secret_name, hosts) in hosts_by_secret {
        let material = match secrets.get(&secret_name) {
            // Not fetched in this reconcile: keep any prior valid certificate.
            None => {
                tracing::warn!(secret = %secret_name, "Ingress TLS Secret was not read");
                CertificateMaterial::TemporarilyUnavailable
            }
            // Fetched and confirmed absent: the prior certificate is removed.
            Some(None) => {
                tracing::warn!(secret = %secret_name, "Ingress TLS Secret does not exist");
                CertificateMaterial::ConfirmedAbsent
            }
            Some(Some(secret)) if secret.type_.as_deref() != Some("kubernetes.io/tls") => {
                tracing::warn!(secret = %secret_name, "Ingress TLS Secret has the wrong type");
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
                            "Ingress TLS Secret is missing tls.crt or tls.key"
                        );
                        CertificateMaterial::TemporarilyUnavailable
                    }
                }
            }
        };

        definitions.push(CertificateDefinition {
            id: CertificateId::new(source.clone(), secret_name),
            source_order: order,
            hosts,
            material,
        });
    }

    definitions
}
