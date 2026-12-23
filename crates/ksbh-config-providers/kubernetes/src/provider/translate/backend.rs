use k8s_openapi::api::{core::v1::Service, networking::v1::IngressBackend};
use ksbh_core::{
    constants,
    routing::{RouteTargetDefinition, ServiceDefinition, ServiceEndpoint, UpstreamTls},
};
use kube::runtime::reflector::{ObjectRef, Store};

use super::TranslateError;

/// Maps one Ingress backend to a route target. A backend that cannot be served
/// yet (missing Service, wrong port, unsupported resource) becomes an unavailable
/// target, which answers 503. A malformed backend is a structural error.
pub(super) fn resolve(
    services: &Store<Service>,
    namespace: &str,
    backend: &IngressBackend,
    tls: Option<&UpstreamTls>,
) -> Result<RouteTargetDefinition, TranslateError> {
    match (&backend.service, &backend.resource) {
        (Some(service), None) => {
            let dns = format!("{}.{}.svc", service.name, namespace);
            let tls = tls.map(|tls| UpstreamTls {
                sni: Some(tls.sni.clone().unwrap_or_else(|| dns.clone())),
                verify_certificate: tls.verify_certificate,
                alternative_name: tls.alternative_name.clone(),
            });

            let mut http2 = false;
            let endpoint = 'endpoint: {
                let reference = ObjectRef::<Service>::new(&service.name).within(namespace);
                let Some(found) = services.get(&reference) else {
                    break 'endpoint None;
                };
                let Some(spec) = found.spec.as_ref() else {
                    break 'endpoint None;
                };

                // Single-stack Services with a cluster IP, which NodePort and LoadBalancer
                // Services have too. Headless, ExternalName, and dual-stack Services are
                // unavailable.
                let cluster_ip = spec.cluster_ip.as_deref().unwrap_or_default();
                let wrong_type = spec
                    .type_
                    .as_deref()
                    .is_some_and(|kind| !matches!(kind, "ClusterIP" | "NodePort" | "LoadBalancer"));
                let dual_stack = spec.cluster_ips.as_ref().is_some_and(|ips| ips.len() != 1);

                if wrong_type || cluster_ip.is_empty() || cluster_ip == "None" || dual_stack {
                    break 'endpoint None;
                }

                let Some(ports) = spec.ports.as_deref() else {
                    break 'endpoint None;
                };
                let Some(requested) = service.port.as_ref() else {
                    break 'endpoint None;
                };

                let selected = match (requested.name.as_deref(), requested.number) {
                    (Some(name), None) => {
                        ports.iter().find(|port| port.name.as_deref() == Some(name))
                    }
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
                        service = service.name,
                        namespace,
                        "appProtocol `h2` needs ksbh.rs/upstream-tls; the backend is unavailable. Use `kubernetes.io/h2c` for plaintext"
                    );
                    break 'endpoint None;
                }

                http2 = matches!(
                    selected.app_protocol.as_deref(),
                    Some("kubernetes.io/h2c" | "h2")
                );

                match u16::try_from(selected.port) {
                    Ok(port) if port != 0 => Some(ServiceEndpoint { host: dns, port }),
                    _ => None,
                }
            };

            Ok(RouteTargetDefinition::Service(ServiceDefinition {
                endpoint,
                tls,
                http2,
            }))
        }

        (None, Some(resource))
            if resource.api_group.as_deref() == Some(constants::KSBH_STATIC_API_GROUP)
                && resource.kind == constants::KSBH_STATIC_KIND =>
        {
            if resource.name != constants::KSBH_STATIC_NAME {
                return Err(TranslateError::InvalidStaticName(resource.name.clone()));
            }

            Ok(RouteTargetDefinition::Static {
                list_directory: None,
            })
        }

        // Other resource backends are unsupported. Keep the route, answer 503.
        (None, Some(_)) => Ok(RouteTargetDefinition::Service(ServiceDefinition {
            endpoint: None,
            tls: None,
            http2: false,
        })),

        _ => Err(TranslateError::InvalidBackend),
    }
}
