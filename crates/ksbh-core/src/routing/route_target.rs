use ::std::sync::Arc;

use pingora::lb::{LoadBalancer, selection::RoundRobin};

use super::RoutingError;

/// Represents provider configuration.
/// `host` will get resolved by pingora.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum RouteTargetDefinition {
    Service { host: String, port: u16 },
    Static,
}

#[derive(Clone)]
pub enum RouteTarget {
    Service(Arc<ServiceTarget>),
    Static,
}

pub struct ServiceTarget {
    host: String,
    port: u16,
    lb: Option<LoadBalancer<RoundRobin>>,
}

impl ::std::fmt::Debug for RouteTarget {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "RouteTarget: {}",
            match self {
                Self::Static => "static".to_string(),
                Self::Service(service) => format!("{}:{}", service.host, service.port),
            }
        )
    }
}

impl ServiceTarget {
    pub fn new(host: String, port: u16) -> Self {
        let addr = format!("{}:{}", host, port);
        let lb = match LoadBalancer::try_from_iter(&[addr]) {
            Ok(lb) => lb,
            Err(e) => {
                tracing::warn!(?e, "failed to create load balancer for {host}:{port}");
                return Self {
                    host,
                    port,
                    lb: None,
                };
            }
        };

        Self {
            host,
            port,
            lb: Some(lb),
        }
    }

    pub fn load_balancer(&self) -> Option<&LoadBalancer<RoundRobin>> {
        self.lb.as_ref()
    }

    pub(crate) fn has_endpoint(&self, host: &str, port: u16) -> bool {
        self.host == host && self.port == port
    }
}

impl RouteTargetDefinition {
    pub(crate) fn normalize(self) -> Result<Self, RoutingError> {
        match self {
            Self::Static => Ok(RouteTargetDefinition::Static),
            Self::Service { host, port } => {
                if host.is_empty() {
                    return Err(RoutingError::InvalidDefinition(
                        "upstream.host cannot be empty".to_string(),
                    ));
                }

                if port == 0 {
                    return Err(RoutingError::InvalidDefinition(
                        "upstream.port cannot be zero".to_string(),
                    ));
                }

                Ok(Self::Service {
                    host: host.to_ascii_lowercase(),
                    port,
                })
            }
        }
    }
}
