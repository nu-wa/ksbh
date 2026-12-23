#[derive(Debug, thiserror::Error)]
pub enum ProxyError {
    #[error("failed to parse request: {0}")]
    RequestParseError(String),
    #[error("internal server error: {0}")]
    InternalError(String),
    #[error("module runtime error '{0}'")]
    ModuleRuntimeError(#[from] crate::modules::wasm::ModuleRuntimeError),
    #[error("http parse error '{0}'")]
    HttpParseError(#[from] http::Error),
    #[error("cookie error '{0}'")]
    CookieError(#[from] crate::cookies::ProxyCookieError),
    #[error("pingora internal error '{0}'")]
    PingoraError(#[from] Box<pingora_core::Error>),
    #[error("request body exceeds the configured limit")]
    RequestBodyTooLarge,

    #[error("request body timed out")]
    RequestBodyTimeout,

    #[error("module '{0}' is not loaded")]
    ModuleNotLoaded(String),
}

impl From<ProxyError> for Box<pingora_core::Error> {
    fn from(value: ProxyError) -> Self {
        match value {
            ProxyError::PingoraError(e) => e,

            value @ ProxyError::RequestParseError(_) => pingora_core::Error::because(
                pingora_core::ErrorType::HTTPStatus(400),
                "failed to process downstream request",
                value,
            )
            .into_down(),

            value @ ProxyError::RequestBodyTooLarge => pingora_core::Error::because(
                pingora_core::ErrorType::HTTPStatus(413),
                "request body too large",
                value,
            )
            .into_down(),

            value @ ProxyError::RequestBodyTimeout => pingora_core::Error::because(
                pingora_core::ErrorType::HTTPStatus(408),
                "request body timed out",
                value,
            )
            .into_down(),

            value @ ProxyError::ModuleNotLoaded(_) => pingora_core::Error::because(
                pingora_core::ErrorType::HTTPStatus(503),
                "required module is not loaded",
                value,
            )
            .into_down(),

            value => pingora_core::Error::because(
                pingora_core::ErrorType::InternalError,
                "ksbh proxy failure",
                value,
            )
            .into_in(),
        }
    }
}
