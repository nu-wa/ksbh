use cookie::time::{Duration, OffsetDateTime};

use crate::configuration::CookieConfig;

#[derive(Debug, Clone)]
pub struct ProxyCookie {
    pub session_id: uuid::Uuid,
    expires_at: i64,
}

#[derive(Debug, thiserror::Error)]
pub enum ProxyCookieError {
    #[error("cookie error: {0}")]
    CookieError(String),
    #[error("no cookie")]
    NoCookie,
    #[error("cookie is invalid {0}")]
    InvalidCookie(String),
    #[error("failed to parse session_id from cookie {0}")]
    ParseUuidError(#[from] uuid::Error),
    #[error("failed to parse expiration from cookie {0}")]
    ParseIntError(#[from] ::std::num::ParseIntError),
    #[error("expired cookie")]
    ExpiredCookie,
    #[error("invalid expiration for cookie")]
    InvalidExpiration,
    #[error("duplicate session cookies")]
    DuplicateCookie,
}

impl ProxyCookie {
    pub fn new(
        session_id: uuid::Uuid,
        configuration: CookieConfig,
    ) -> Result<Self, ProxyCookieError> {
        let now = OffsetDateTime::now_utc();
        let ttl_seconds = i64::try_from(configuration.expiration.as_secs())
            .map_err(|_| ProxyCookieError::InvalidExpiration)?;

        let ttl = Duration::seconds(ttl_seconds);

        Ok(Self {
            session_id,
            expires_at: now
                .checked_add(ttl)
                .ok_or(ProxyCookieError::InvalidExpiration)?
                .unix_timestamp(),
        })
    }

    pub fn from_session(
        cookie_settings: &CookieConfig,
        session: &pingora_proxy::Session,
    ) -> Result<Self, ProxyCookieError> {
        let mut matching_cookie = None;

        for cookie in session.req_header().headers.get_all(http::header::COOKIE) {
            let cookie_str = std::str::from_utf8(cookie.as_bytes())
                .map_err(|_| ProxyCookieError::CookieError("Invalid UTF-8".into()))?;

            for cookie in cookie::Cookie::split_parse(cookie_str).flatten() {
                if cookie.name() != cookie_settings.name {
                    continue;
                }

                if matching_cookie.is_some() {
                    return Err(ProxyCookieError::DuplicateCookie);
                }

                matching_cookie = Some(cookie.into_owned());
            }
        }

        let mut jar = cookie::CookieJar::new();

        jar.add_original(matching_cookie.ok_or(ProxyCookieError::NoCookie)?);

        Self::from_jar(&jar, cookie_settings)
    }

    pub fn from_cookie_header(
        cookie_settings: &CookieConfig,
        cookie_header: &str,
    ) -> Result<Self, ProxyCookieError> {
        let mut matching_cookie = None;

        for cookie in cookie::Cookie::split_parse(cookie_header).flatten() {
            if cookie.name() != cookie_settings.name {
                continue;
            }

            if matching_cookie.is_some() {
                return Err(ProxyCookieError::DuplicateCookie);
            }

            matching_cookie = Some(cookie.into_owned());
        }

        let mut jar = cookie::CookieJar::new();

        jar.add_original(matching_cookie.ok_or(ProxyCookieError::NoCookie)?);

        Self::from_jar(&jar, cookie_settings)
    }

    fn from_jar(
        jar: &cookie::CookieJar,
        cookie_settings: &CookieConfig,
    ) -> Result<Self, ProxyCookieError> {
        let cookie = jar
            .private(&cookie_settings.key)
            .get(&cookie_settings.name)
            .ok_or(ProxyCookieError::NoCookie)?;
        let (session_id, expires_at) =
            cookie
                .value()
                .split_once(":")
                .ok_or(ProxyCookieError::InvalidCookie(
                    "Failed to parse".to_string(),
                ))?;

        let expires_at_secs: i64 = expires_at.parse()?;
        let now = OffsetDateTime::now_utc();

        if expires_at_secs <= now.unix_timestamp() {
            return Err(ProxyCookieError::ExpiredCookie);
        }

        Ok(Self {
            session_id: session_id.parse::<uuid::Uuid>()?,
            expires_at: expires_at_secs,
        })
    }

    pub fn to_cookie_header(
        &self,
        cookie_settings: &CookieConfig,
    ) -> Result<String, ProxyCookieError> {
        let ttl_seconds = i64::try_from(cookie_settings.expiration.as_secs())
            .map_err(|_| ProxyCookieError::InvalidExpiration)?;

        let ttl = Duration::seconds(ttl_seconds);

        let expiration = OffsetDateTime::from_unix_timestamp(self.expires_at)
            .map_err(|_| ProxyCookieError::InvalidExpiration)?;

        let mut jar = cookie::CookieJar::new();

        jar.private_mut(&cookie_settings.key).add(
            cookie::CookieBuilder::new(
                cookie_settings.name.clone(),
                format!("{}:{}", self.session_id, self.expires_at),
            )
            .secure(cookie_settings.secure)
            .http_only(true)
            .same_site(cookie_settings.same_site.into())
            .path("/")
            .max_age(ttl)
            .expires(expiration),
        );

        jar.get(&cookie_settings.name)
            .map(ToString::to_string)
            .ok_or(ProxyCookieError::NoCookie)
    }
}
