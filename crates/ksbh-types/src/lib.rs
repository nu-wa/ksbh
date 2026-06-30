//! This crate holds common types used in the workspace.
pub use http;

pub mod error;
pub mod ksbh_str;
pub mod providers;
pub mod requests;
pub mod serde_utils;
pub use ksbh_str::{
    KsbhArc, KsbhBoxError, KsbhHashMap, KsbhHeapStr, KsbhMap, KsbhPathBuf, KsbhStr, KsbhVec,
};

pub mod prelude {
    pub use crate::providers::proxy::ProxyProviderError;
    pub use crate::requests::{
        HttpContext, HttpQuery, HttpRequest, HttpRequestError, HttpResponse,
    };
}

/// Port configuration for HTTP and HTTPS listeners.
#[derive(Debug, Clone, serde::Deserialize)]
pub struct Ports {
    pub http: u16,
    pub https: u16,
}
