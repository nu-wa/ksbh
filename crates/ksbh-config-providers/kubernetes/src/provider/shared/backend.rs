use ::std::collections::BTreeMap;

use k8s_openapi::{
    api::{core::v1::Service, networking::v1::ServiceBackendPort},
    apimachinery::pkg::util::intstr::IntOrString,
};
use ksbh_core::routing::{ServiceDefinition, ServiceEndpoint, UpstreamTls};

/// Maps a Service name and port to a service target. A Service that cannot be
/// served yet (missing, wrong type, wrong port) gives a target without an
/// endpoint, which answers 503.
pub(in crate::provider) fn service_target(
    services: &BTreeMap<String, Service>,
    namespace: &str,
    name: &str,
    port: Option<&ServiceBackendPort>,
    tls: Option<&UpstreamTls>,
) -> ServiceDefinition {
    let dns = format!("{name}.{namespace}.svc");
    let tls = tls.map(|tls| UpstreamTls {
        sni: Some(tls.sni.clone().unwrap_or_else(|| dns.clone())),
        verify_certificate: tls.verify_certificate,
        alternative_name: tls.alternative_name.clone(),
        ca: tls.ca.clone(),
        subject_alt_names: tls.subject_alt_names.clone(),
    });

    let mut http2 = false;
    let endpoint = 'endpoint: {
        let Some(found) = services.get(name) else {
            break 'endpoint None;
        };
        let Some(spec) = found.spec.as_ref() else {
            break 'endpoint None;
        };

        // Single-stack Services with a cluster IP, which NodePort and LoadBalancer
        // Services have too, and headless Services. ExternalName and dual-stack
        // Services are unavailable.
        let cluster_ip = spec.cluster_ip.as_deref().unwrap_or_default();
        let wrong_type = spec
            .type_
            .as_deref()
            .is_some_and(|kind| !matches!(kind, "ClusterIP" | "NodePort" | "LoadBalancer"));
        let dual_stack = spec.cluster_ips.as_ref().is_some_and(|ips| ips.len() != 1);

        // A headless Service has no virtual IP: its DNS name resolves to the
        // pods, which are spoken to on the target port.
        let headless = cluster_ip == "None";

        if wrong_type || cluster_ip.is_empty() || (dual_stack && !headless) {
            break 'endpoint None;
        }

        let Some(ports) = spec.ports.as_deref() else {
            break 'endpoint None;
        };
        let Some(requested) = port else {
            break 'endpoint None;
        };

        let selected = match (requested.name.as_deref(), requested.number) {
            (Some(port_name), None) => ports
                .iter()
                .find(|port| port.name.as_deref() == Some(port_name)),
            (None, Some(number)) => ports.iter().find(|port| port.port == number),
            _ => None,
        };
        let Some(selected) = selected else {
            break 'endpoint None;
        };

        if selected.protocol.as_deref().unwrap_or("TCP") != "TCP" {
            break 'endpoint None;
        }

        if selected.app_protocol.as_deref() == Some("h2") && tls.is_none() {
            tracing::warn!(
                service = name,
                namespace,
                "appProtocol `h2` needs ksbh.rs/upstream-tls; the backend is unavailable. Use `kubernetes.io/h2c` for plaintext"
            );
            break 'endpoint None;
        }

        http2 = matches!(
            selected.app_protocol.as_deref(),
            Some("kubernetes.io/h2c" | "h2")
        );

        let port = match (&selected.target_port, headless) {
            (Some(IntOrString::Int(target)), true) => *target,
            (Some(IntOrString::String(_)), true) => break 'endpoint None,
            _ => selected.port,
        };

        match u16::try_from(port) {
            Ok(port) if port != 0 => Some(ServiceEndpoint { host: dns, port }),
            _ => None,
        }
    };

    ServiceDefinition {
        endpoint,
        tls,
        http2,
        invalid: false,
        filters: Default::default(),
    }
}
