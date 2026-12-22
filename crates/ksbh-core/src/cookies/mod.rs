use ::std::io::Write as _;

use aes_gcm::{AeadInPlace, Nonce, Tag};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use cookie::time::{Duration, OffsetDateTime};

use crate::configuration::CookieConfig;

/// Room for the cookie name, a separator and the longest DNS name.
const AAD_CAPACITY: usize = 512;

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
}

impl ProxyCookie {
    /// What a cookie is sealed against: its name and the host it was issued on, so a cookie taken
    /// from one site is not a session on another. `None` when the two do not fit.
    fn associated_data(name: &str, host: &str) -> Option<([u8; AAD_CAPACITY], usize)> {
        let mut data = [0u8; AAD_CAPACITY];
        let mut writer = ::std::io::Cursor::new(&mut data[..]);
        for part in [name.as_bytes(), b"\0", host.as_bytes()] {
            writer.write_all(part).ok()?;
        }
        let length = usize::try_from(writer.position()).ok()?;

        Some((data, length))
    }

    pub fn new(
        session_id: uuid::Uuid,
        configuration: &CookieConfig,
    ) -> Result<Self, ProxyCookieError> {
        let now = OffsetDateTime::now_utc();
        let ttl_seconds = i64::try_from(configuration.ttl.as_secs())
            .map_err(|_error| ProxyCookieError::InvalidExpiration)?;

        let ttl = Duration::seconds(ttl_seconds);

        Ok(Self {
            session_id,
            expires_at: now
                .checked_add(ttl)
                .ok_or(ProxyCookieError::InvalidExpiration)?
                .unix_timestamp(),
        })
    }

    /// True once less than half of `ttl` is left, so a busy session is re-issued at most about
    /// twice per ttl instead of on every response.
    pub fn needs_renewal(&self, ttl: ::std::time::Duration, now: i64) -> bool {
        let half_ttl = i64::try_from(ttl.as_secs() / 2).unwrap_or(i64::MAX);
        self.expires_at.saturating_sub(now) < half_ttl
    }

    pub fn from_session(
        cookie_settings: &CookieConfig,
        session: &pingora_proxy::Session,
        host: &str,
    ) -> Result<Self, ProxyCookieError> {
        // Another site on the same domain can plant a cookie with our name, so the first one that
        // opens is the session. Only a few are tried: each attempt is a decryption.
        let mut failure = ProxyCookieError::NoCookie;
        let mut attempts = 0;

        for header in session.req_header().headers.get_all(http::header::COOKIE) {
            let header = std::str::from_utf8(header.as_bytes())
                .map_err(|_error| ProxyCookieError::CookieError("Invalid UTF-8".into()))?;

            for cookie in cookie::Cookie::split_parse(header).flatten() {
                if cookie.name() != cookie_settings.name {
                    continue;
                }

                if attempts == 8 {
                    return Err(failure);
                }
                attempts += 1;

                match Self::decrypt(cookie.value(), cookie_settings, host) {
                    Ok(opened) => return Ok(opened),
                    Err(error) => failure = error,
                }
            }
        }

        Err(failure)
    }

    /// Opens a value written by `to_cookie_header`. The format is that of the `cookie` crate's
    /// private jar: base64 of a 12-byte nonce, the ciphertext and a 16-byte tag, encrypted with
    /// AES-256-GCM. The jar uses the cookie name as associated data, KSBH uses the name and the
    /// host. Done on the stack, because this runs on every request.
    fn decrypt(
        value: &str,
        cookie_settings: &CookieConfig,
        host: &str,
    ) -> Result<Self, ProxyCookieError> {
        let (aad, aad_length) =
            Self::associated_data(&cookie_settings.name, host).ok_or(ProxyCookieError::NoCookie)?;
        const NONCE_LEN: usize = 12;
        const TAG_LEN: usize = 16;

        // A session cookie is about 120 characters. Anything this buffer cannot hold is not ours.
        let mut buffer = [0u8; 192];
        let length = STANDARD
            .decode_slice(value, &mut buffer)
            .map_err(|_error| ProxyCookieError::NoCookie)?;
        if length < NONCE_LEN + TAG_LEN {
            return Err(ProxyCookieError::NoCookie);
        }

        #[expect(
            clippy::indexing_slicing,
            reason = "length is the decoded length within buffer"
        )]
        let (nonce, sealed) = buffer[..length].split_at_mut(NONCE_LEN);
        let (ciphertext, tag) = sealed.split_at_mut(sealed.len() - TAG_LEN);
        let (Ok(nonce_bytes), Ok(tag_bytes)) = (
            <[u8; NONCE_LEN]>::try_from(&*nonce),
            <[u8; TAG_LEN]>::try_from(&*tag),
        ) else {
            return Err(ProxyCookieError::NoCookie);
        };
        cookie_settings
            .cipher
            .decrypt_in_place_detached(
                &Nonce::from(nonce_bytes),
                aad.get(..aad_length).ok_or(ProxyCookieError::NoCookie)?,
                ciphertext,
                &Tag::from(tag_bytes),
            )
            .map_err(|_error| ProxyCookieError::NoCookie)?;

        let plaintext =
            std::str::from_utf8(ciphertext).map_err(|_error| ProxyCookieError::NoCookie)?;
        let (session_id, expires_at) = plaintext
            .split_once(':')
            .ok_or_else(|| ProxyCookieError::InvalidCookie("Failed to parse".to_string()))?;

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
        host: &str,
    ) -> Result<String, ProxyCookieError> {
        let (aad, aad_length) = Self::associated_data(&cookie_settings.name, host)
            .ok_or_else(|| ProxyCookieError::CookieError("host is too long".to_string()))?;

        let ttl_seconds = i64::try_from(cookie_settings.ttl.as_secs())
            .map_err(|_error| ProxyCookieError::InvalidExpiration)?;

        let ttl = Duration::seconds(ttl_seconds);

        let expiration = OffsetDateTime::from_unix_timestamp(self.expires_at)
            .map_err(|_error| ProxyCookieError::InvalidExpiration)?;

        // The same format the `cookie` crate's private jar writes (see `decrypt`), sealed on the
        // stack. The longest plaintext is a UUID, a colon and an i64: 57 bytes.
        let mut plaintext = ::std::io::Cursor::new([0u8; 57]);
        write!(plaintext, "{}:{}", self.session_id, self.expires_at)
            .map_err(|error| ProxyCookieError::CookieError(error.to_string()))?;
        let length = plaintext.position() as usize;
        let mut ciphertext = plaintext.into_inner();
        #[expect(
            clippy::indexing_slicing,
            reason = "length is the cursor position within the buffer"
        )]
        let ciphertext = &mut ciphertext[..length];

        let nonce: [u8; 12] = rand::random();
        let tag = cookie_settings
            .cipher
            .encrypt_in_place_detached(
                &Nonce::from(nonce),
                aad.get(..aad_length)
                    .ok_or_else(|| ProxyCookieError::CookieError("host is too long".to_string()))?,
                ciphertext,
            )
            .map_err(|error| ProxyCookieError::CookieError(error.to_string()))?;

        let mut sealed = [0u8; 12 + 57 + 16];
        let mut writer = ::std::io::Cursor::new(&mut sealed[..]);
        for part in [&nonce[..], &*ciphertext, &tag[..]] {
            writer
                .write_all(part)
                .map_err(|error| ProxyCookieError::CookieError(error.to_string()))?;
        }
        let mut value = [0u8; 116];
        #[expect(
            clippy::indexing_slicing,
            reason = "nonce, ciphertext and tag together fit in sealed"
        )]
        let encoded = STANDARD
            .encode_slice(&sealed[..12 + length + 16], &mut value)
            .map_err(|error| ProxyCookieError::CookieError(error.to_string()))?;
        #[expect(clippy::indexing_slicing, reason = "encoded is within value")]
        let value = ::std::str::from_utf8(&value[..encoded])
            .map_err(|error| ProxyCookieError::CookieError(error.to_string()))?;

        Ok(
            cookie::CookieBuilder::new(cookie_settings.name.as_str(), value)
                .secure(cookie_settings.secure)
                .http_only(true)
                .same_site(cookie_settings.same_site.into())
                .path("/")
                .max_age(ttl)
                .expires(expiration)
                .build()
                .to_string(),
        )
    }
}

#[cfg(test)]
mod tests;
