use ::std::collections::BTreeMap;

use gateway_api::backendtlspolicies::{
    BackendTlsPolicy, BackendTlsPolicyValidationSubjectAltNamesType as SanType,
};
use k8s_openapi::api::core::v1::Service;
use openssl::x509::X509;

use ksbh_core::routing::{SubjectAltName, UpstreamTls};

/// Why KSBH cannot follow a BackendTLSPolicy. Each names the conditions the
/// policy's status reports.
#[derive(Debug, PartialEq)]
pub(in crate::provider::gateway) enum Refusal {
    /// Asks for something KSBH does not support.
    Unsupported(String),
    /// caCertificateRefs KSBH cannot use: of a kind other than ConfigMap or
    /// Secret, or to an object without a valid `ca.crt`. `reason` is the
    /// ResolvedRefs reason of the first. `none_valid` when every reference is
    /// one of them.
    InvalidReferences {
        reason: &'static str,
        message: String,
        none_valid: bool,
    },
}

impl ::std::fmt::Display for Refusal {
    fn fmt(&self, f: &mut ::std::fmt::Formatter<'_>) -> ::std::fmt::Result {
        let (Self::Unsupported(message) | Self::InvalidReferences { message, .. }) = self;
        f.write_str(message)
    }
}

/// The TLS settings for a backendRef from the BackendTLSPolicies of its
/// namespace: `Ok(None)` when no policy targets it, `Err` with the reason when
/// the policy that does asks for something KSBH does not support or names a
/// CA that is missing.
///
/// A policy for the backend's port, by `sectionName`, wins over one for the
/// whole Service; among equals the oldest wins. KSBH verifies the backend's
/// certificate against the system CAs, or the `ca.crt` of the ConfigMaps and
/// Secrets the policy names. It sends `validation.hostname` as SNI and checks the
/// certificate against it, or against `validation.subjectAltNames` when set.
pub(super) fn upstream_tls(
    backend_tls: &super::BackendTls,
    service: Option<&Service>,
    name: &str,
    port: Option<i32>,
) -> Result<Option<UpstreamTls>, String> {
    let port_name = service
        .and_then(|service| service.spec.as_ref())
        .and_then(|spec| spec.ports.as_deref())
        .and_then(|ports| ports.iter().find(|found| Some(found.port) == port))
        .and_then(|found| found.name.as_deref());
    let targets = |policy: &&BackendTlsPolicy, section: bool| {
        policy.spec.target_refs.iter().any(|target| {
            target.group.is_empty()
                && target.kind == "Service"
                && target.name == name
                && match (&target.section_name, section) {
                    (Some(target_section), true) => Some(target_section.as_str()) == port_name,
                    (None, false) => true,
                    _ => false,
                }
        })
    };
    let policies = &backend_tls.policies;
    let policy = policies
        .iter()
        .find(|policy| targets(policy, true))
        .or_else(|| policies.iter().find(|policy| targets(policy, false)));

    match policy {
        None => Ok(None),
        Some(policy) => policy_tls(policy, &backend_tls.cas)
            .map(Some)
            .map_err(|refusal| refusal.to_string()),
    }
}

/// The TLS settings `policy` asks for, or why KSBH cannot follow it. `cas`
/// holds the `ca.crt` of ConfigMaps and Secrets of the policy's namespace, by
/// kind and name.
///
/// As the Gateway API asks, one invalid caCertificateRef is enough to refuse
/// the policy, so that connections fail rather than trust fewer CAs.
pub(in crate::provider::gateway) fn policy_tls(
    policy: &BackendTlsPolicy,
    cas: &BTreeMap<(String, String), String>,
) -> Result<UpstreamTls, Refusal> {
    let policy_name = policy.metadata.name.as_deref().unwrap_or_default();
    let validation = &policy.spec.validation;
    let unsupported = |feature: &str| {
        Err(Refusal::Unsupported(format!(
            "BackendTLSPolicy {policy_name} uses {feature}, which KSBH does not support"
        )))
    };

    let mut subject_alt_names = Vec::new();
    for name in validation.subject_alt_names.as_deref().unwrap_or_default() {
        let found = match name.r#type {
            SanType::Hostname => name.hostname.clone().map(SubjectAltName::Dns),
            SanType::Uri => name.uri.clone().map(SubjectAltName::Uri),
        };
        let Some(found) = found else {
            return Err(Refusal::Unsupported(format!(
                "BackendTLSPolicy {policy_name} has a subjectAltName without its value"
            )));
        };
        subject_alt_names.push(found);
    }
    if policy
        .spec
        .options
        .as_ref()
        .is_some_and(|options| !options.is_empty())
    {
        return unsupported("options");
    }

    let references = validation
        .ca_certificate_refs
        .as_deref()
        .unwrap_or_default();
    let ca = match (references, validation.well_known_ca_certificates.as_deref()) {
        ([], Some("System")) => None,
        ([], _) => return unsupported("wellKnownCACertificates other than System"),
        (_, Some(_)) => return unsupported("both caCertificateRefs and wellKnownCACertificates"),
        (references, None) => {
            let mut bundle = String::new();
            let mut invalid = Vec::new();

            for reference in references {
                let kind = reference.kind.as_str();
                if !reference.group.is_empty() || !matches!(kind, "ConfigMap" | "Secret") {
                    invalid.push((
                        "InvalidKind",
                        format!(
                            "caCertificateRef {} is a {kind}, which KSBH does not support",
                            reference.name
                        ),
                    ));
                    continue;
                }
                let pem = cas
                    .get(&(kind.to_string(), reference.name.clone()))
                    .filter(|pem| {
                        X509::stack_from_pem(pem.as_bytes())
                            .is_ok_and(|certificates| !certificates.is_empty())
                    });
                let Some(pem) = pem else {
                    invalid.push((
                        "InvalidCACertificateRef",
                        format!("{kind} {} has no valid ca.crt", reference.name),
                    ));
                    continue;
                };
                bundle.push_str(pem);
                bundle.push('\n');
            }

            if let Some((reason, _)) = invalid.first() {
                let messages: Vec<&str> = invalid
                    .iter()
                    .map(|(_, message)| message.as_str())
                    .collect();
                return Err(Refusal::InvalidReferences {
                    reason,
                    message: format!("BackendTLSPolicy {policy_name}: {}", messages.join("; ")),
                    none_valid: bundle.is_empty(),
                });
            }

            Some(bundle)
        }
    };

    Ok(UpstreamTls {
        sni: Some(validation.hostname.clone()),
        verify_certificate: true,
        alternative_name: None,
        ca,
        subject_alt_names,
    })
}

#[cfg(test)]
mod tests {
    use gateway_api::backendtlspolicies::{
        BackendTlsPolicySpec, BackendTlsPolicyTargetRefs, BackendTlsPolicyValidation,
        BackendTlsPolicyValidationCaCertificateRefs, BackendTlsPolicyValidationSubjectAltNames,
    };
    use k8s_openapi::api::core::v1::{ServicePort, ServiceSpec};

    use super::super::BackendTls;

    use super::*;

    fn policy(name: &str, section: Option<&str>, hostname: &str) -> BackendTlsPolicy {
        let mut policy = BackendTlsPolicy::new(
            name,
            BackendTlsPolicySpec {
                options: None,
                target_refs: vec![BackendTlsPolicyTargetRefs {
                    group: String::new(),
                    kind: "Service".to_string(),
                    name: "web".to_string(),
                    section_name: section.map(str::to_string),
                }],
                validation: BackendTlsPolicyValidation {
                    ca_certificate_refs: None,
                    hostname: hostname.to_string(),
                    subject_alt_names: None,
                    well_known_ca_certificates: Some("System".to_string()),
                },
            },
        );
        policy.metadata.namespace = Some("apps".to_string());
        policy
    }

    fn service() -> Service {
        Service {
            spec: Some(ServiceSpec {
                ports: Some(vec![ServicePort {
                    name: Some("https".to_string()),
                    port: 443,
                    ..Default::default()
                }]),
                ..Default::default()
            }),
            ..Default::default()
        }
    }

    fn sni(result: Result<Option<UpstreamTls>, String>) -> Option<String> {
        result.ok().flatten().and_then(|tls| tls.sni)
    }

    #[test]
    fn a_policy_for_the_port_wins_over_one_for_the_service() {
        let policies = [
            policy("whole", None, "whole.example.com"),
            policy("port", Some("https"), "port.example.com"),
            policy("other-port", Some("admin"), "admin.example.com"),
        ];
        let service = service();
        let policies = BackendTls {
            policies: policies.to_vec(),
            cas: BTreeMap::new(),
        };

        assert_eq!(
            sni(upstream_tls(&policies, Some(&service), "web", Some(443))),
            Some("port.example.com".to_string())
        );
        assert_eq!(
            sni(upstream_tls(&policies, Some(&service), "web", Some(8443))),
            Some("whole.example.com".to_string())
        );
        assert_eq!(
            upstream_tls(&policies, Some(&service), "other", Some(443)),
            Ok(None)
        );
    }

    /// A self-signed certificate, as PEM.
    fn certificate() -> Option<String> {
        let key = openssl::pkey::PKey::from_rsa(openssl::rsa::Rsa::generate(2048).ok()?).ok()?;
        let mut name = openssl::x509::X509NameBuilder::new().ok()?;
        name.append_entry_by_text("CN", "e2e-ca").ok()?;
        let name = name.build();
        let mut builder = X509::builder().ok()?;
        builder.set_subject_name(&name).ok()?;
        builder.set_issuer_name(&name).ok()?;
        builder.set_pubkey(&key).ok()?;
        let not_before = openssl::asn1::Asn1Time::days_from_now(0).ok()?;
        builder.set_not_before(&not_before).ok()?;
        let not_after = openssl::asn1::Asn1Time::days_from_now(1).ok()?;
        builder.set_not_after(&not_after).ok()?;
        builder
            .sign(&key, openssl::hash::MessageDigest::sha256())
            .ok()?;
        String::from_utf8(builder.build().to_pem().ok()?).ok()
    }

    #[test]
    fn a_policy_takes_its_ca_from_the_configmaps_and_secrets_it_names() {
        let mut with_ca = policy("own-ca", None, "web.example.com");
        with_ca.spec.validation.well_known_ca_certificates = None;
        let reference = |kind: &str, name: &str| BackendTlsPolicyValidationCaCertificateRefs {
            group: String::new(),
            kind: kind.to_string(),
            name: name.to_string(),
        };
        with_ca.spec.validation.ca_certificate_refs = Some(vec![
            reference("ConfigMap", "ca"),
            reference("Secret", "ca"),
        ]);
        let pem = certificate().unwrap_or_default();
        let ca = |kind: &str, pem: &str| ((kind.to_string(), "ca".to_string()), pem.to_string());
        let tls = |cas: &[((String, String), String)]| {
            policy_tls(&with_ca, &cas.iter().cloned().collect())
        };

        let found = tls(&[ca("ConfigMap", &pem), ca("Secret", &pem)])
            .ok()
            .and_then(|tls| tls.ca);
        assert!(found.is_some_and(|bundle| bundle.matches(pem.trim()).count() == 2));

        let one_invalid = tls(&[ca("ConfigMap", &pem), ca("Secret", "not a certificate")]);
        assert!(matches!(
            one_invalid,
            Err(Refusal::InvalidReferences {
                reason: "InvalidCACertificateRef",
                none_valid: false,
                ..
            })
        ));
        assert!(matches!(
            tls(&[]),
            Err(Refusal::InvalidReferences {
                none_valid: true,
                ..
            })
        ));

        let mut wrong_kind = with_ca.clone();
        wrong_kind.spec.validation.ca_certificate_refs = Some(vec![reference("Pod", "ca")]);
        assert!(matches!(
            policy_tls(&wrong_kind, &BTreeMap::new()),
            Err(Refusal::InvalidReferences {
                reason: "InvalidKind",
                ..
            })
        ));
    }

    #[test]
    fn subject_alt_names_are_passed_on() {
        let mut with_names = policy("names", None, "web.example.com");
        let name = |r#type, hostname: Option<&str>, uri: Option<&str>| {
            BackendTlsPolicyValidationSubjectAltNames {
                hostname: hostname.map(str::to_string),
                r#type,
                uri: uri.map(str::to_string),
            }
        };
        with_names.spec.validation.subject_alt_names = Some(vec![
            name(SanType::Hostname, Some("web.internal"), None),
            name(SanType::Uri, None, Some("spiffe://cluster/ns/apps/sa/web")),
        ]);
        let mut policies = BackendTls {
            policies: vec![with_names],
            cas: BTreeMap::new(),
        };
        let tls = |policies: &BackendTls| upstream_tls(policies, None, "web", Some(443));

        assert_eq!(
            tls(&policies)
                .ok()
                .flatten()
                .map(|tls| tls.subject_alt_names),
            Some(vec![
                SubjectAltName::Dns("web.internal".to_string()),
                SubjectAltName::Uri("spiffe://cluster/ns/apps/sa/web".to_string()),
            ])
        );

        policies.policies[0].spec.validation.subject_alt_names =
            Some(vec![name(SanType::Uri, Some("web.internal"), None)]);
        assert!(tls(&policies).ok().is_none(), "a URI without its value");
    }
}
