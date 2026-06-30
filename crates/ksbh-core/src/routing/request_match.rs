#[derive(Debug, Clone)]
pub struct RequestMatchModule {
    pub name: crate::KsbhArc<ksbh_types::KsbhStr>,
    pub mod_spec: crate::KsbhArc<crate::modules::ModuleConfigurationSpec>,
    pub config_blob: crate::KsbhArc<crate::KsbhVec<u8>>,
}

pub type RequestMatchModules = crate::KsbhArc<[RequestMatchModule]>;

#[derive(Debug, Clone)]
pub struct RequestMatch {
    pub destination: super::RoutingDestination,
    pub modules: RequestMatchModules,
    pub peer_options: Option<ksbh_types::providers::proxy::peer_options::PeerOptions>,
}
