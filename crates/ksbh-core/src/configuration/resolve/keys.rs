use super::super::{ConfigurationError, session_config, validation::*};

pub(super) fn sessions(
    raw: session_config::SessionConfig,
) -> Result<session_config::ResolvedSessionConfig, ConfigurationError> {
    let cookie_key = match &raw.cookie.key {
        Some(value) => {
            let bytes = resolve_value("sessions.cookie.key", value)?;
            cookie::Key::try_from(bytes.as_slice()).map_err(|_error| {
                ConfigurationError::InvalidValue {
                    key: "sessions.cookie.key",
                    message: "must contain at least 64 bytes".to_string(),
                }
            })?
        }
        None => {
            tracing::warn!(
                "cookie key was generated for you, please provide your own, otherwise sessions won't survive on restarts."
            );
            cookie::Key::generate()
        }
    };

    Ok(session_config::ResolvedSessionConfig {
        cookie: session_config::ResolvedCookieConfig {
            name: raw.cookie.name,
            secure: raw.cookie.secure,
            same_site: raw.cookie.same_site,
            cipher: <aes_gcm::Aes256Gcm as aes_gcm::KeyInit>::new_from_slice(
                cookie_key.encryption(),
            )
            .map_err(|error| ConfigurationError::InvalidValue {
                key: "sessions.cookie.key",
                message: error.to_string(),
            })?,
            key: cookie_key,
            ttl: tokio::time::Duration::from_secs(raw.ttl_seconds.get() as u64),
        },
    })
}

pub(super) fn reputation_key(
    configured: Option<&super::super::ConfigSecretVariable>,
) -> Result<[u8; 32], ConfigurationError> {
    let mut reputation_key = [0u8; 32];

    match configured {
        Some(value) => {
            let bytes = resolve_value("proxy.reputation_key", value)?;
            if bytes.len() != 32 {
                return Err(ConfigurationError::InvalidValue {
                    key: "proxy.reputation_key",
                    message: "must be exactly 32 bytes".to_string(),
                });
            }

            reputation_key.copy_from_slice(&bytes);
        }
        None => {
            tracing::warn!(
                "reputation_key was generated for you, please provide your own, otherwise reputation won't survive on restarts."
            );
            use rand::RngCore;

            rand::rngs::OsRng.try_fill_bytes(&mut reputation_key)?;
        }
    }

    Ok(reputation_key)
}
