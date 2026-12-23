mod annotations;
mod backend;
mod tls;

use ::std::collections::{BTreeMap, HashSet};

use k8s_openapi::api::{
    core::v1::{Secret, Service},
    networking::v1::{Ingress, IngressSpec},
};
use ksbh_core::{
    certs::CertificateDefinition,
    routing::{HostMatch, PathType, RouteDefinition},
    runtime::{FallbackDefinition, SourceDefinition, SourceId},
};

/// Structural problems with an Ingress. Each one keeps the last valid state.
#[derive(Debug, thiserror::Error)]
pub(super) enum TranslateError {
    #[error("Ingress is missing its spec")]
    MissingSpec,
    #[error("path type `{0}` is unsupported")]
    InvalidPathType(String),
    #[error("path is required for path type `{0}`")]
    MissingPath(String),
    #[error("Ingress backend must contain exactly one of `service` or `resource`")]
    InvalidBackend,
    #[error("Static resource backend must be named `default`, found `{0}`")]
    InvalidStaticName(String),
    #[error("route `{0}` is declared more than once with the same host and path type")]
    DuplicateRoute(String),
    #[error("annotation `{annotation}` contains an empty module name")]
    EmptyModuleName { annotation: &'static str },
    #[error("annotation `{annotation}` has invalid boolean value `{value}`")]
    InvalidBoolean {
        annotation: &'static str,
        value: String,
    },
}

/// Routes and certificates derived from one Ingress.
pub(super) struct Translated {
    pub(super) source: SourceDefinition,
    pub(super) certificates: Vec<CertificateDefinition>,
}

/// Lowercases a host and removes one trailing dot.
pub(super) fn normalize_host(host: &str) -> String {
    let lowered = host.to_ascii_lowercase();
    lowered
        .strip_suffix('.')
        .unwrap_or(lowered.as_str())
        .to_string()
}

/// Names of the Services an Ingress routes to. A name can appear more than once.
pub(super) fn service_names(spec: &IngressSpec) -> impl Iterator<Item = &str> {
    spec.rules
        .iter()
        .flatten()
        .filter_map(|rule| rule.http.as_ref())
        .flat_map(|http| http.paths.iter())
        .map(|path| &path.backend)
        .chain(spec.default_backend.iter())
        .filter_map(|backend| backend.service.as_ref())
        .map(|service| service.name.as_str())
}

pub(super) fn translate(
    ingress: &Ingress,
    namespace: &str,
    source: SourceId,
    order: u64,
    services: &BTreeMap<String, Service>,
    secrets: &BTreeMap<String, Option<Secret>>,
) -> Result<Translated, TranslateError> {
    let spec = ingress.spec.as_ref().ok_or(TranslateError::MissingSpec)?;

    let annotations = ingress.metadata.annotations.clone().unwrap_or_default();
    let annotations = annotations::parse(&annotations)?;
    let modules = annotations.modules;
    let upstream_tls = annotations.upstream_tls;

    let rules = spec.rules.as_deref().unwrap_or_default();
    let mut routes = Vec::new();
    let mut seen_routes: HashSet<(String, String, String)> = HashSet::new();

    for rule in rules {
        let host = match rule.host.as_deref() {
            None => HostMatch::Any,
            Some(raw) => {
                let host = normalize_host(raw);

                if host.starts_with("*.") {
                    HostMatch::Wildcard(host)
                } else {
                    HostMatch::Exact(host)
                }
            }
        };

        // A rule with only a host is valid, and leaves that host to the default backend.
        let Some(http) = rule.http.as_ref() else {
            continue;
        };

        for path in &http.paths {
            let path_type = match path.path_type.as_str() {
                "Exact" => PathType::Exact,
                "Prefix" => PathType::Prefix,
                "ImplementationSpecific" => PathType::ImplementationSpecific,
                other => return Err(TranslateError::InvalidPathType(other.to_string())),
            };

            let route_path = match (&path.path, &path_type) {
                (Some(path), _) => path.clone(),
                (None, PathType::ImplementationSpecific) => "/".to_string(),
                (None, _) => return Err(TranslateError::MissingPath(path.path_type.clone())),
            };

            let route_key = (
                rule.host.as_deref().map(normalize_host).unwrap_or_default(),
                route_path.clone(),
                path.path_type.clone(),
            );

            if !seen_routes.insert(route_key) {
                return Err(TranslateError::DuplicateRoute(route_path));
            }

            let target =
                backend::resolve(services, namespace, &path.backend, upstream_tls.as_ref())?;

            routes.push(RouteDefinition {
                host: host.clone(),
                path: route_path,
                path_type,
                target,
                modules: modules.clone(),
            });
        }
    }

    let fallback = match spec.default_backend.as_ref() {
        Some(backend) => Some(FallbackDefinition {
            target: backend::resolve(services, namespace, backend, upstream_tls.as_ref())?,
            modules,
        }),
        None => None,
    };

    let rule_hosts: Vec<String> = rules
        .iter()
        .filter_map(|rule| rule.host.as_deref())
        .map(normalize_host)
        .collect();

    let certificates = tls::certificate_definitions(
        &source,
        order,
        spec.tls.as_deref().unwrap_or_default(),
        &rule_hosts,
        secrets,
    );

    Ok(Translated {
        source: SourceDefinition {
            id: source,
            order,
            routes,
            fallback,
        },
        certificates,
    })
}
