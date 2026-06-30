use ksbh_types::providers::proxy::peer_options::PeerOptions;
use ksbh_types::requests::http_request::HttpRequest;
use ksbh_types::{KsbhBoxError, KsbhHashMap, KsbhStr};

use crate::certs::Certificate;
use crate::modules::{ModuleConfigurationSpec, ModuleConfigurationValues};
use crate::routing::HostPaths;
use crate::routing::request_match::{RequestMatch, RequestMatchModule};
use crate::routing::router::{IngressModuleConfig, RuntimeStateSnapshot};

/// Read-only interface to the router. Used by the proxy at request time.
pub trait RouterRead: Send + Sync {
    fn find_route(&self, request: &HttpRequest) -> Option<RequestMatch>;
    fn get_global_modules_configs(&self) -> crate::KsbhVec<RequestMatchModule>;
    fn snapshot_runtime_state(&self) -> RuntimeStateSnapshot;
}

/// Write interface to the router. Used by config providers.
pub trait RouterWrite: Send + Sync {
    fn upsert_module(
        &self,
        name: &str,
        global: bool,
        config: ModuleConfigurationValues,
        spec: ModuleConfigurationSpec,
    );
    fn delete_module_config(&self, name: &str);
    fn insert_ingress(
        &self,
        ingress_name: &str,
        namespace: &str,
        hosts: crate::KsbhVec<(crate::KsbhArc<str>, HostPaths)>,
        module_config: IngressModuleConfig,
        peer_options: Option<PeerOptions>,
    );
    fn delete_ingress(&self, ingress_name: &str);
    fn reload_ingresses(&self);
    fn update_ksbh_namespace_labels(&self, labels: KsbhHashMap<KsbhStr, KsbhStr>);
}

/// Read-only cert access. Used by TLS termination.
#[async_trait::async_trait]
pub trait CertsRead: Send + Sync {
    async fn get_cert(&self, name: &str) -> Option<Certificate>;
}

/// Write cert access. Used by cert sources.
#[async_trait::async_trait]
pub trait CertsWrite: Send + Sync {
    async fn add_cert(
        &self,
        name: &str,
        private_key: pingora_core::tls::pkey::PKey<pingora_core::tls::pkey::Private>,
        certs: crate::KsbhVec<pingora_core::tls::x509::X509>,
        domains: crate::KsbhVec<KsbhStr>,
        wildcards: crate::KsbhVec<KsbhStr>,
    ) -> Result<(), KsbhBoxError>;
    fn delete_cert(&self, name: &str);
}
