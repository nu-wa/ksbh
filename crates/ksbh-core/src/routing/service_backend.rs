#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum RoutingDestination {
    Upstream(Upstream),
    Static,
    InternalError(http::StatusCode),
    Error(&'static str),
    None,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Upstream {
    pub name: ksbh_types::KsbhStr,
    pub port: u16,
}
