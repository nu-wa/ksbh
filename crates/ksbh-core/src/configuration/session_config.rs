use ::std::num::NonZeroUsize;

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
    pub ttl_seconds: NonZeroUsize,
    pub cookie: ResolvedCookieConfig,
}

#[derive(Clone)]
pub struct ResolvedCookieConfig {
    pub name: String,
    pub secure: bool,
    pub same_site: SameSiteConfig,
    pub key: cookie::Key,
}

#[derive(Debug, Clone, Copy, Default, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SameSiteConfig {
    Strict,

    #[default]
    Lax,

    None,
}

impl Default for SessionConfig {
    fn default() -> Self {
        Self {
            ttl_seconds: NonZeroUsize::new(300).unwrap(),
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
