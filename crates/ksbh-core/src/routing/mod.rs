pub mod cors;
pub mod filters;
pub mod host;
pub mod modules;
pub mod path_type;
pub mod route;
pub mod route_table;
pub mod route_target;

pub use ksbh_modules_runtime::prelude::ModuleConfig;

pub use cors::Cors;
pub use filters::{BackendFilters, HeaderEdits, Mirror, PathRewrite, Redirect, RouteFilters};
pub use host::{HostMatch, HostRoutes};
pub use modules::{ConfiguredModule, ModuleChain, ModuleDefinition, ModuleScope, ModuleSelection};
pub use path_type::PathType;
pub use route::{
    MatchedRoute, Patterns, Route, RouteConditions, RouteDefinition, RouteRequest, RouteScheme,
};
pub use route_table::RouteTable;
pub(crate) use route_target::SubjectAltNameMatched;
pub use route_target::{
    RouteTarget, RouteTargetDefinition, ServiceDefinition, ServiceEndpoint, ServiceTarget,
    SubjectAltName, UpstreamTls,
};

/// Errors related to routing
#[derive(Debug, thiserror::Error)]
pub enum RoutingError {
    #[error("configuration is invalid ({0})")]
    InvalidDefinition(String),
    #[error("route conflict {0:?}")]
    RouteConflict(Box<route::RouteDefinition>),
}
