use ::std::net::{IpAddr, SocketAddr};

use super::{ConfigSecretVariable, ConfigurationError};

pub fn require_non_empty(key: &'static str, value: &str) -> Result<(), ConfigurationError> {
    if value.trim().is_empty() {
        return Err(ConfigurationError::EmptyValue(key.to_string()));
    }

    Ok(())
}

pub fn require_readable_file(
    key: &'static str,
    value: &::std::path::Path,
) -> Result<(), ConfigurationError> {
    if value.as_os_str().is_empty() {
        return Err(ConfigurationError::EmptyValue(key.to_string()));
    }

    match ::std::fs::metadata(value).map_err(|source| ConfigurationError::InvalidPath {
        key,
        path: value.to_owned(),
        source,
    }) {
        Ok(metadata) => {
            if !metadata.is_file() {
                return Err(ConfigurationError::InvalidValue {
                    key,
                    message: format!("'{}' is not a file", value.display()),
                });
            }
        }
        Err(e) => {
            return Err(e);
        }
    };

    ::std::fs::File::open(value).map_err(|source| ConfigurationError::InvalidPath {
        key,
        path: value.to_owned(),
        source,
    })?;

    Ok(())
}

pub fn require_readable_directory(
    key: &'static str,
    value: &::std::path::Path,
) -> Result<(), ConfigurationError> {
    if value.as_os_str().is_empty() {
        return Err(ConfigurationError::EmptyValue(key.to_string()));
    }

    match ::std::fs::metadata(value).map_err(|source| ConfigurationError::InvalidPath {
        key,
        path: value.to_owned(),
        source,
    }) {
        Ok(metadata) => {
            if !metadata.is_dir() {
                return Err(ConfigurationError::InvalidValue {
                    key,
                    message: format!("'{}' is not a directory", value.display()),
                });
            }
        }
        Err(e) => {
            return Err(e);
        }
    };

    ::std::fs::read_dir(value).map_err(|source| ConfigurationError::InvalidPath {
        key,
        path: value.to_owned(),
        source,
    })?;

    Ok(())
}

pub fn resolve_value(
    key: &'static str,
    value: &ConfigSecretVariable,
) -> Result<Vec<u8>, ConfigurationError> {
    match value {
        ConfigSecretVariable::Literal(value) => {
            require_non_empty(key, value)?;

            Ok(value.to_owned().into_bytes())
        }
        ConfigSecretVariable::File { file } => {
            require_readable_file(key, file)?;

            ::std::fs::read(file).map_err(|source| ConfigurationError::InvalidPath {
                key,
                path: file.to_owned(),
                source,
            })
        }
    }
}

pub fn listeners_overlap(left: &SocketAddr, right: &SocketAddr) -> bool {
    if left.port() != right.port() {
        return false;
    }

    match (left.ip(), right.ip()) {
        (IpAddr::V4(left), IpAddr::V4(right)) => {
            left == right || left.is_unspecified() || right.is_unspecified()
        }
        (IpAddr::V6(left), IpAddr::V6(right)) => {
            left == right || left.is_unspecified() || right.is_unspecified()
        }
        _ => false,
    }
}

pub fn require_distinct_listeners(
    listeners: &[(&str, &SocketAddr)],
) -> Result<(), ConfigurationError> {
    for (index, (left_name, left)) in listeners.iter().enumerate() {
        #[expect(
            clippy::indexing_slicing,
            reason = "index comes from enumerating listeners"
        )]
        for (right_name, right) in &listeners[index + 1..] {
            if listeners_overlap(left, right) {
                return Err(ConfigurationError::InvalidValue {
                    key: "listeners",
                    message: format!(
                        "'{left_name}' ({left}) overlaps with '{right_name}' ({right})"
                    ),
                });
            }
        }
    }

    Ok(())
}

pub fn require_duration_non_zero(
    key: &'static str,
    duration: &tokio::time::Duration,
) -> Result<(), ConfigurationError> {
    if duration.is_zero() {
        return Err(ConfigurationError::InvalidValue {
            key,
            message: "duration cannot be zero".to_string(),
        });
    }

    Ok(())
}
