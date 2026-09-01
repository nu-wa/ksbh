pub mod host;
pub mod modules;
pub mod path_type;
pub mod route;
pub mod route_table;
pub mod route_target;

pub use host::{HostMatch, HostRoutes};
pub use modules::{ConfiguredModule, ModuleChain, ModuleDefinition, ModuleSelection};
pub use path_type::PathType;
pub use route::{MatchedRoute, Route, RouteDefinition};
pub use route_table::RouteTable;
pub use route_target::{RouteTarget, RouteTargetDefinition, ServiceTarget};

pub use ksbh_modules_runtime::prelude::ModuleConfig;

/// Errors related to routing
#[derive(Debug, thiserror::Error)]
pub enum RoutingError {
    #[error("configuration is invalid ({0})")]
    InvalidDefinition(String),
    #[error("io error '{0}'")]
    IOError(#[from] ::std::io::Error),
    #[error("upstream error failed to resolve host")]
    UpstreamResolutionError,
    #[error("route conflict {0:?}")]
    RouteConflict(route::RouteDefinition),
}
