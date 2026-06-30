pub mod active_call;
pub mod host_functions;
pub mod module_host;
pub mod module_instance;

#[derive(Debug, Clone)]
pub struct ModuleCallInput<'a> {
    pub stage: ksbh_modules_abi::prelude::KSBHModuleStage,
    pub module_name: &'a str,
    pub module_type: String,
    pub config_blob: &'a [u8],
    pub observed: &'a crate::proxy::ObservedRequest,
    pub headers: &'a http::HeaderMap,
    pub body: Option<&'a bytes::Bytes>,
    pub internal_path: &'a str,
    pub needs_session_cookie: bool,
}

#[derive(Debug)]
pub enum ModuleCallOutcome {
    Pass,
    Stop(http::Response<bytes::Bytes>),
    PassModified(HeaderModifications),
    Error(String),
}

#[derive(Debug, Default, Clone)]
pub struct HeaderModifications {
    pub set: crate::KsbhVec<(http::HeaderName, http::HeaderValue)>,
    pub remove: crate::KsbhVec<http::HeaderName>,
    pub body: Option<bytes::Bytes>,
}

impl HeaderModifications {
    pub fn is_empty(&self) -> bool {
        self.set.is_empty() && self.remove.is_empty() && self.body.is_none()
    }

    pub fn merge(&mut self, other: HeaderModifications) {
        self.set.extend(other.set);
        self.remove.extend(other.remove);
        if other.body.is_some() {
            self.body = other.body;
        }
    }
}
