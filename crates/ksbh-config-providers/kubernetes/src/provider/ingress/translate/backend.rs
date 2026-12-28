use ::std::collections::BTreeMap;

use k8s_openapi::api::{core::v1::Service, networking::v1::IngressBackend};
use ksbh_core::{
    constants,
    routing::{RouteTargetDefinition, ServiceDefinition, UpstreamTls},
};

use super::TranslateError;
use crate::provider::shared;

/// Maps one Ingress backend to a route target. A backend that cannot be served
/// yet (missing Service, wrong port, unsupported resource) becomes an unavailable
/// target, which answers 503. A malformed backend is a structural error.
pub(super) fn resolve(
    services: &BTreeMap<String, Service>,
    namespace: &str,
    backend: &IngressBackend,
    tls: Option<&UpstreamTls>,
) -> Result<RouteTargetDefinition, TranslateError> {
    match (&backend.service, &backend.resource) {
        (Some(service), None) => Ok(RouteTargetDefinition::Service(shared::service_target(
            services,
            namespace,
            &service.name,
            service.port.as_ref(),
            tls,
        ))),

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
            invalid: false,
            filters: Default::default(),
        })),

        _ => Err(TranslateError::InvalidBackend),
    }
}
