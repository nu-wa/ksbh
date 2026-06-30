#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    #[error("validation error: {0}")]
    Validation(String),
    #[error("missing mandatory value: {0}")]
    MissingMandatoryValue(String),
    #[error("configuration error: {0}")]
    Config(String),
    #[error("parsing error: {0}")]
    Parsing(String),
}

impl From<config::ConfigError> for ConfigError {
    fn from(value: config::ConfigError) -> Self {
        Self::Config(value.to_string())
    }
}

impl From<Box<dyn ::std::error::Error + 'static>> for ConfigError {
    fn from(value: Box<dyn ::std::error::Error + 'static>) -> Self {
        Self::Parsing(value.to_string())
    }
}
