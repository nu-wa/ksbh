pub mod peer_options;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ProxyProviderError {
    #[error("{0}")]
    InternalErrorDetailed(String),
    #[error("InternalError")]
    InternalError,
    #[error("{0}")]
    ParsingError(String),
    #[error("RouteNotFound")]
    RouteNotFound,
}

impl From<http::uri::InvalidUri> for ProxyProviderError {
    fn from(value: http::uri::InvalidUri) -> Self {
        Self::ParsingError(value.to_string())
    }
}

impl From<http::header::InvalidHeaderValue> for ProxyProviderError {
    fn from(value: http::header::InvalidHeaderValue) -> Self {
        Self::ParsingError(value.to_string())
    }
}

impl From<http::header::MaxSizeReached> for ProxyProviderError {
    fn from(value: http::header::MaxSizeReached) -> Self {
        Self::ParsingError(value.to_string())
    }
}

impl From<Box<pingora::Error>> for ProxyProviderError {
    fn from(value: Box<pingora::Error>) -> Self {
        Self::ParsingError(value.to_string())
    }
}

#[derive(Debug)]
pub struct UpstreamPeer {
    pub address: String,
    pub peer_options: Option<crate::providers::proxy::peer_options::PeerOptions>,
}
