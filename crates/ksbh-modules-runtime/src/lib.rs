wasmtime::component::bindgen!({
    world: "ksbh-module",
    path: "wit/modules.wit",
    additional_derives: [PartialEq],
    imports: {
        default: async | trappable
    },
    exports: {
        default: async
    }
});

pub mod prelude {
    pub use crate::ksbh::module::types::{
        Call, Capability, Header, HeaderOperation, Method, ModuleConfig, ModuleError, ModuleEvent,
        ModuleMetadata, Outcome, QueryParameter, Request, RequestCall, RequestChanges,
        RequestCookie, RequestPart, Response, ResponseChanges, ResponseHead, Scheme,
    };
}
