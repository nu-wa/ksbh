use crate::owned_module_response::RequestModifications;

pub enum ModuleResult {
    Pass,
    PassModified(RequestModifications),
    Stop(Option<http::Response<bytes::Bytes>>),
    Error(Option<http::Response<bytes::Bytes>>),
}
