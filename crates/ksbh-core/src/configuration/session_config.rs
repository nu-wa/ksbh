use ::std::num::NonZeroUsize;

use tokio::time::Duration;

use super::ConfigSecretVariable;

#[derive(Debug, Clone, serde::Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct SessionConfig {
    pub ttl_seconds: NonZeroUsize,
    pub cookie: CookieConfig,
}

#[derive(Debug, Clone, serde::Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct CookieConfig {
    pub name: String,
    pub secure: bool,
    pub same_site: SameSiteConfig,
    pub key: Option<ConfigSecretVariable>,
}

#[derive(Clone)]
pub struct ResolvedSessionConfig {
    pub cookie: ResolvedCookieConfig,
}

#[derive(Clone)]
pub struct ResolvedCookieConfig {
    pub name: String,
    pub secure: bool,
    pub same_site: SameSiteConfig,
    pub key: cookie::Key,
    /// Built from `key` once. Setting up AES costs more than decrypting a cookie with it.
    pub cipher: aes_gcm::Aes256Gcm,
    pub ttl: Duration,
}

#[derive(Debug, Clone, Copy, Default, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SameSiteConfig {
    Strict,

    #[default]
    Lax,

    None,
}

#[expect(
    clippy::unreachable,
    reason = "evaluated at compile time, a zero here fails the build"
)]
const DEFAULT_TTL_SECONDS: NonZeroUsize = match NonZeroUsize::new(300) {
    Some(ttl) => ttl,
    None => unreachable!(),
};

impl Default for SessionConfig {
    fn default() -> Self {
        Self {
            ttl_seconds: DEFAULT_TTL_SECONDS,
            cookie: CookieConfig::default(),
        }
    }
}

impl Default for CookieConfig {
    fn default() -> Self {
        Self {
            name: crate::constants::KSBH_COOKIE_NAME.to_string(),
            secure: true,
            same_site: SameSiteConfig::default(),
            key: None,
        }
    }
}

impl From<SameSiteConfig> for cookie::SameSite {
    fn from(value: SameSiteConfig) -> Self {
        match value {
            SameSiteConfig::Strict => Self::Strict,
            SameSiteConfig::Lax => Self::Lax,
            SameSiteConfig::None => Self::None,
        }
    }
}
