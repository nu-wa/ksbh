use ::std::collections::{BTreeMap, BTreeSet};

use gateway_api::gateways::{
    Gateway, GatewayListeners, GatewayListenersTlsCertificateRefs, GatewayListenersTlsMode,
};
use k8s_openapi::api::core::v1::Secret;
use ksbh_core::{
    certs::{CertificateDefinition, CertificateId},
    routing::HostMatch,
    runtime::SourceId,
};
use openssl::{pkey::PKey, x509::X509};

use crate::provider::shared::{self, normalize_host};

/// The namespace and name of every Secret a Gateway terminates TLS with. A
/// Secret can appear more than once.
pub(super) fn secret_refs(gateway: &Gateway) -> impl Iterator<Item = (&str, &str)> {
    gateway
        .spec
        .listeners
        .iter()
        .flat_map(terminated_refs)
        .filter_map(|reference| secret_ref(gateway, reference))
}

/// Where a Secret is kept among a Gateway's Secrets, and the name of its
/// certificate: its name in the Gateway's namespace, `namespace/name` in
/// another.
pub(super) fn secret_key(gateway: &Gateway, namespace: &str, name: &str) -> String {
    if gateway.metadata.namespace.as_deref() == Some(namespace) {
        name.to_string()
    } else {
        format!("{namespace}/{name}")
    }
}

/// Builds one certificate per Secret, bound to the hostnames of the HTTPS
/// listeners that use it. A listener without a hostname binds its certificate
/// to the names the certificate carries; an explicit hostname elsewhere wins
/// over those. Secrets in `refused`, by namespace and name, are left out.
pub(super) fn definitions(
    source: &SourceId,
    order: u64,
    gateway: &Gateway,
    secrets: &BTreeMap<String, Option<Secret>>,
    refused: &BTreeSet<(String, String)>,
) -> Vec<CertificateDefinition> {
    let mut hosts_by_secret: BTreeMap<String, Vec<HostMatch>> = BTreeMap::new();

    for listener in &gateway.spec.listeners {
        let references: Vec<_> = terminated_refs(listener).collect();

        if references.is_empty() {
            continue;
        }

        let host = match listener.hostname.as_deref().map(normalize_host) {
            None => HostMatch::Any,
            Some(host) if host.starts_with("*.") => HostMatch::Wildcard(host),
            Some(host) => HostMatch::Exact(host),
        };

        for reference in references {
            let Some((namespace, name)) = secret_ref(gateway, reference) else {
                continue;
            };
            if refused.contains(&(namespace.to_string(), name.to_string())) {
                continue;
            }

            let hosts = hosts_by_secret
                .entry(secret_key(gateway, namespace, name))
                .or_default();

            if !hosts.contains(&host) {
                hosts.push(host.clone());
            }
        }
    }

    hosts_by_secret
        .into_iter()
        .map(|(key, hosts)| CertificateDefinition {
            material: shared::certificate_material(&key, secrets),
            id: CertificateId::new(source.clone(), key),
            source_order: order,
            hosts,
        })
        .collect()
}

/// Why a listener's certificate references do not resolve, as the reason and
/// message of its `ResolvedRefs` condition, or `Ok` when every one is a TLS
/// Secret KSBH may read, holding a valid certificate and key.
pub(super) fn listener_refs(
    gateway: &Gateway,
    listener: &GatewayListeners,
    secrets: &BTreeMap<String, Option<Secret>>,
    refused: &BTreeSet<(String, String)>,
) -> Result<(), (&'static str, String)> {
    for reference in terminated_refs(listener) {
        let Some((namespace, name)) = secret_ref(gateway, reference) else {
            return Err((
                "InvalidCertificateRef",
                format!("certificateRef {} is not a Secret", reference.name),
            ));
        };
        if refused.contains(&(namespace.to_string(), name.to_string())) {
            return Err((
                "RefNotPermitted",
                format!("no ReferenceGrant allows Secret {namespace}/{name}"),
            ));
        }
        let pair = secrets
            .get(&secret_key(gateway, namespace, name))
            .and_then(Option::as_ref)
            .filter(|secret| secret.type_.as_deref() == Some("kubernetes.io/tls"))
            .and_then(|secret| secret.data.as_ref())
            .and_then(|data| Some((data.get("tls.key")?, data.get("tls.crt")?)));
        // Parsing is enough here. Whether the certificate's names suit KSBH
        // is for the runtime to say.
        let valid = pair.is_some_and(|(key, certificate)| {
            PKey::private_key_from_pem(&key.0).is_ok()
                && X509::stack_from_pem(&certificate.0)
                    .is_ok_and(|certificates| !certificates.is_empty())
        });
        if !valid {
            return Err((
                "InvalidCertificateRef",
                format!("Secret {namespace}/{name} is not a TLS Secret with a valid certificate"),
            ));
        }
    }
    Ok(())
}

/// The certificate references of an HTTPS listener that terminates TLS.
fn terminated_refs(
    listener: &GatewayListeners,
) -> impl Iterator<Item = &GatewayListenersTlsCertificateRefs> {
    listener
        .tls
        .as_ref()
        .filter(|_| listener.protocol == "HTTPS")
        .filter(|tls| tls.mode != Some(GatewayListenersTlsMode::Passthrough))
        .and_then(|tls| tls.certificate_refs.as_ref())
        .into_iter()
        .flatten()
}

/// The namespace and name of a reference to a Secret, or `None` for another kind.
fn secret_ref<'a>(
    gateway: &'a Gateway,
    reference: &'a GatewayListenersTlsCertificateRefs,
) -> Option<(&'a str, &'a str)> {
    let core_group = reference.group.as_deref().is_none_or(str::is_empty);
    let secret_kind = reference
        .kind
        .as_deref()
        .is_none_or(|kind| kind == "Secret");
    let namespace = reference
        .namespace
        .as_deref()
        .or(gateway.metadata.namespace.as_deref())?;

    (core_group && secret_kind).then_some((namespace, reference.name.as_str()))
}

#[cfg(test)]
mod tests {
    use gateway_api::gateways::{GatewayListenersTls, GatewaySpec};

    use super::*;

    fn listener(
        name: &str,
        protocol: &str,
        hostname: Option<&str>,
        secrets: &[&str],
    ) -> GatewayListeners {
        GatewayListeners {
            name: name.to_string(),
            protocol: protocol.to_string(),
            port: 443,
            hostname: hostname.map(str::to_string),
            tls: Some(GatewayListenersTls {
                certificate_refs: Some(
                    secrets
                        .iter()
                        .map(|secret| GatewayListenersTlsCertificateRefs {
                            name: secret.to_string(),
                            ..Default::default()
                        })
                        .collect(),
                ),
                ..Default::default()
            }),
            ..Default::default()
        }
    }

    fn gateway(listeners: Vec<GatewayListeners>) -> Gateway {
        let mut gateway = Gateway::new(
            "edge",
            GatewaySpec {
                gateway_class_name: "ksbh".to_string(),
                listeners,
                ..Default::default()
            },
        );
        gateway.metadata.namespace = Some("web".to_string());
        gateway
    }

    fn source() -> SourceId {
        SourceId::new("test".to_string())
    }

    fn hosts(gateway: &Gateway) -> Vec<(CertificateId, Vec<HostMatch>)> {
        definitions(&source(), 0, gateway, &BTreeMap::new(), &BTreeSet::new())
            .into_iter()
            .map(|definition| (definition.id, definition.hosts))
            .collect()
    }

    #[test]
    fn one_secret_on_two_listeners_binds_both_hosts() {
        let gateway = gateway(vec![
            listener("a", "HTTPS", Some("App.Example.com."), &["cert"]),
            listener("b", "HTTPS", Some("*.example.com"), &["cert"]),
        ]);

        assert_eq!(
            hosts(&gateway),
            vec![(
                CertificateId::new(source(), "cert".to_string()),
                vec![
                    HostMatch::Exact("app.example.com".to_string()),
                    HostMatch::Wildcard("*.example.com".to_string()),
                ],
            )]
        );
    }

    #[test]
    fn listeners_that_do_not_terminate_tls_bind_nothing() {
        let mut passthrough = listener("pass", "TLS", Some("a.example.com"), &["cert"]);
        if let Some(tls) = passthrough.tls.as_mut() {
            tls.mode = Some(GatewayListenersTlsMode::Passthrough);
        }
        let gateway = gateway(vec![
            listener("http", "HTTP", Some("a.example.com"), &["cert"]),
            passthrough,
        ]);

        assert_eq!(hosts(&gateway), Vec::new());
    }

    #[test]
    fn a_listener_without_hostname_binds_the_certificate_names() {
        let gateway = gateway(vec![listener("no-host", "HTTPS", None, &["cert"])]);

        assert_eq!(
            hosts(&gateway),
            vec![(
                CertificateId::new(source(), "cert".to_string()),
                vec![HostMatch::Any]
            )]
        );
    }

    #[test]
    fn references_to_another_namespace_are_named_after_it_unless_refused() {
        let mut remote = listener("remote", "HTTPS", Some("a.example.com"), &["cert"]);
        if let Some(reference) = remote
            .tls
            .as_mut()
            .and_then(|tls| tls.certificate_refs.as_mut())
            .and_then(|refs| refs.first_mut())
        {
            reference.namespace = Some("other".to_string());
        }
        let gateway = gateway(vec![remote]);

        assert_eq!(
            hosts(&gateway),
            vec![(
                CertificateId::new(source(), "other/cert".to_string()),
                vec![HostMatch::Exact("a.example.com".to_string())]
            )]
        );
        let refused = BTreeSet::from([("other".to_string(), "cert".to_string())]);
        assert!(definitions(&source(), 0, &gateway, &BTreeMap::new(), &refused).is_empty());
        assert_eq!(
            listener_refs(
                &gateway,
                &gateway.spec.listeners[0],
                &BTreeMap::new(),
                &refused
            )
            .err()
            .map(|(reason, _)| reason),
            Some("RefNotPermitted")
        );
    }
}
