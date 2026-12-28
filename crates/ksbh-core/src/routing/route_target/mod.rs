use ::std::sync::Arc;

use rand::Rng;

use super::RoutingError;

mod service;

pub use service::ServiceTarget;
pub(crate) use service::SubjectAltNameMatched;

/// Represents provider configuration.
/// `host` will get resolved by pingora.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum RouteTargetDefinition {
    Service(ServiceDefinition),
    /// Several Services sharing the requests in proportion to their weights.
    /// A Service with weight 0 gets none.
    Weighted(Vec<(ServiceDefinition, u32)>),
    Static {
        list_directory: Option<bool>,
    },
}

/// A name the backend's certificate must hold, from a BackendTLSPolicy.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum SubjectAltName {
    Dns(String),
    Uri(String),
}

#[derive(Clone)]
pub enum RouteTarget {
    Service(Arc<ServiceTarget>),
    Weighted(Arc<[(Arc<ServiceTarget>, u32)]>),
    Static { list_directory: Option<bool> },
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ServiceDefinition {
    pub endpoint: Option<ServiceEndpoint>,
    pub tls: Option<UpstreamTls>,
    /// The backend is spoken to in HTTP/2: h2c, or h2 over TLS when `tls` is set.
    pub http2: bool,
    /// Without an endpoint, the reference itself is invalid: requests get 500
    /// rather than 503, as the Gateway API asks.
    pub invalid: bool,
    /// What this backend changes in its requests, after the route's filters.
    pub filters: Option<Box<super::BackendFilters>>,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ServiceEndpoint {
    pub host: String,
    pub port: u16,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct UpstreamTls {
    pub sni: Option<String>,
    pub verify_certificate: bool,
    pub alternative_name: Option<String>,
    /// The CAs that sign the backend's certificate, as PEM. `None` uses the
    /// system CAs.
    pub ca: Option<String>,
    /// When not empty, the certificate must hold one of these names, and is no
    /// longer checked against the SNI.
    pub subject_alt_names: Vec<SubjectAltName>,
}

impl ::std::fmt::Debug for RouteTarget {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let describe = |service: &ServiceTarget| match &service.definition.endpoint {
            Some(endpoint) => format!("{}:{}", endpoint.host, endpoint.port),
            None => "unavailable service".to_string(),
        };

        write!(
            f,
            "RouteTarget: {}",
            match self {
                Self::Static { .. } => "static".to_string(),
                Self::Service(service) => describe(service),
                Self::Weighted(services) => services
                    .iter()
                    .map(|(service, weight)| format!("{} ({weight})", describe(service)))
                    .collect::<Vec<_>>()
                    .join(", "),
            }
        )
    }
}

impl RouteTarget {
    /// The Service for one request: the only one, or one picked at random in
    /// proportion to the weights. `None` for a static target, or when every
    /// weight is 0.
    pub fn pick_service(&self) -> Option<&Arc<ServiceTarget>> {
        let services = match self {
            Self::Static { .. } => return None,
            Self::Service(service) => return Some(service),
            Self::Weighted(services) => services,
        };
        let total: u64 = services.iter().map(|(_, weight)| u64::from(*weight)).sum();
        if total == 0 {
            return None;
        }

        let mut ticket = rand::thread_rng().gen_range(0..total);
        services.iter().find_map(|(service, weight)| {
            let weight = u64::from(*weight);
            if ticket < weight {
                Some(service)
            } else {
                ticket -= weight;
                None
            }
        })
    }
}

impl RouteTargetDefinition {
    pub(crate) fn normalize(self) -> Result<Self, RoutingError> {
        match self {
            Self::Static { list_directory } => Ok(RouteTargetDefinition::Static { list_directory }),
            Self::Service(def) => Ok(Self::Service(def.normalize()?)),
            Self::Weighted(services) => Ok(Self::Weighted(
                services
                    .into_iter()
                    .map(|(def, weight)| Ok((def.normalize()?, weight)))
                    .collect::<Result<_, RoutingError>>()?,
            )),
        }
    }
}

impl ServiceDefinition {
    fn normalize(mut self) -> Result<Self, RoutingError> {
        if let Some(filters) = &self.filters {
            filters.validate()?;
        }

        if let Some(endpoint) = self.endpoint.as_mut() {
            if endpoint.host.is_empty() {
                return Err(RoutingError::InvalidDefinition(
                    "upstream.host cannot be empty".to_string(),
                ));
            }

            endpoint.host = endpoint.host.to_ascii_lowercase();

            if endpoint.port == 0 {
                return Err(RoutingError::InvalidDefinition(
                    "upstream.port cannot be zero".to_string(),
                ));
            }
        }

        if let Some(tls) = self.tls.as_mut() {
            for name in &mut tls.subject_alt_names {
                let (SubjectAltName::Dns(value) | SubjectAltName::Uri(value)) = name;
                if value.is_empty() {
                    return Err(RoutingError::InvalidDefinition(
                        "upstream.tls.subject_alt_names cannot hold an empty name".to_string(),
                    ));
                }
                if let SubjectAltName::Dns(dns) = name {
                    *dns = dns.to_ascii_lowercase();
                }
            }

            if let Some(sni) = &tls.sni
                && sni.is_empty()
            {
                return Err(RoutingError::InvalidDefinition(
                    "upstream.tls.sni cannot be empty".to_string(),
                ));
            }

            if let Some(an) = &tls.alternative_name
                && an.is_empty()
            {
                return Err(RoutingError::InvalidDefinition(
                    "upstream.tls.alternative_name cannot be empty".to_string(),
                ));
            }

            if let Some(ca) = &tls.ca
                && openssl::x509::X509::stack_from_pem(ca.as_bytes())
                    .map_or(true, |certificates| certificates.is_empty())
            {
                return Err(RoutingError::InvalidDefinition(
                    "upstream.tls.ca holds no PEM certificate".to_string(),
                ));
            }
        }

        Ok(self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn service(port: u16) -> Arc<ServiceTarget> {
        Arc::new(ServiceTarget::new(ServiceDefinition {
            endpoint: Some(ServiceEndpoint {
                host: "127.0.0.1".to_string(),
                port,
            }),
            tls: None,
            http2: false,
            invalid: false,
            filters: Default::default(),
        }))
    }

    fn port(service: &ServiceTarget) -> Option<u16> {
        service
            .definition
            .endpoint
            .as_ref()
            .map(|endpoint| endpoint.port)
    }

    #[test]
    fn weighted_services_share_requests_by_weight() {
        let target = RouteTarget::Weighted(Arc::from([
            (service(1), 3),
            (service(2), 1),
            (service(3), 0),
        ]));
        let mut counts = [0_u32; 4];

        for _ in 0..4000 {
            let picked = target.pick_service().and_then(|service| port(service));
            counts[usize::from(picked.unwrap_or_default())] += 1;
        }

        assert_eq!(counts[0], 0, "a pick always finds a service");
        assert_eq!(counts[3], 0, "weight 0 gets no requests");
        assert!((2700..3300).contains(&counts[1]), "{counts:?}");
        assert!((700..1300).contains(&counts[2]), "{counts:?}");
    }

    #[test]
    fn weights_that_are_all_zero_pick_nothing() {
        let target = RouteTarget::Weighted(Arc::from([(service(1), 0)]));
        assert!(target.pick_service().is_none());
    }
}
