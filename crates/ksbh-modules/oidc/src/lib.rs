//! OpenID Connect authentication module.
//!
//! Runs the authorization code flow with PKCE. The callback is
//! `{callback-path}{configured-module-name}/callback`, which KSBH dispatches
//! to this module before route lookup. A pending login lives in a sealed cookie in the
//! browser, so visitors who have not signed in cost no storage. A sign-in is stored with the
//! host session storage. Provider calls go through the host `http.fetch` import.

mod provider;
mod session;

use ::std::time::{SystemTime, UNIX_EPOCH};

use aes_gcm::{
    Aes256Gcm, KeyInit, Nonce,
    aead::{Aead, AeadCore, OsRng, Payload},
};
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};

use ksbh_modules_sdk::{
    Call, Header, Module, ModuleConfig, ModuleError, ModuleMetadata, Outcome, Request, RequestCall,
    Scheme, config_value, continue_request, header, module_metadata, redirect, request_call,
    respond_text,
};

const DEFAULT_SESSION_TTL_SECS: u64 = 3600;
const FLOW_STATE_TTL_SECS: u64 = 300;
/// How long after a sign-in expires its refresh token can still renew it. The host caps this at
/// `storage.max_ttl`.
const REFRESH_WINDOW_SECS: u64 = 7 * 24 * 3600;
const FLOW_COOKIE: &str = "ksbh_oidc_flow";
/// Browsers drop cookies over about 4 KB, and the return path is most of the flow cookie.
const MAX_RETURN_PATH_BYTES: usize = 2048;
const FAVICON_PATH: &str = "/favicon.ico";

pub struct Oidc;

struct Settings<'a> {
    provider: provider::OidcConfig<'a>,
    session_ttl_secs: u64,
    enable_refresh: bool,
}

impl<'a> Settings<'a> {
    fn parse(configuration: &'a [ModuleConfig]) -> Result<Self, ModuleError> {
        let required = |name: &str| {
            config_value(configuration, name)
                .ok_or_else(|| ModuleError::InvalidConfiguration(format!("{name} is required")))
        };

        let session_ttl_secs = match config_value(configuration, "session_ttl_seconds") {
            None => DEFAULT_SESSION_TTL_SECS,
            Some(value) => value
                .parse::<u64>()
                .ok()
                .filter(|secs| *secs > 0)
                .ok_or_else(|| {
                    ModuleError::InvalidConfiguration(
                        "session_ttl_seconds must be a positive integer".to_string(),
                    )
                })?,
        };

        let enable_refresh = match config_value(configuration, "enable_refresh") {
            None | Some("false") => false,
            Some("true") => true,
            Some(_) => {
                return Err(ModuleError::InvalidConfiguration(
                    "enable_refresh must be true or false".to_string(),
                ));
            }
        };

        Ok(Self {
            provider: provider::OidcConfig {
                issuer_url: required("issuer_url")?,
                client_id: required("client_id")?,
                client_secret: required("client_secret")?,
            },
            session_ttl_secs,
            enable_refresh,
        })
    }
}

impl Module for Oidc {
    fn metadata() -> ModuleMetadata {
        module_metadata! {
            mod_type: "oidc",
            events: [BeforeRouting],
            capabilities: [Storage, OutboundHttp, Clock, SecureRandom, Logging],
            reads: [Headers, Cookies, QueryParameters],
        }
    }

    fn validate_config(configuration: &[ModuleConfig]) -> Result<(), ModuleError> {
        Settings::parse(configuration).map(|_| ())
    }

    fn handle(call: Call) -> Result<Outcome, ModuleError> {
        let call = request_call(&call);
        let settings = Settings::parse(&call.configuration)?;
        let request = &call.request;
        let path = request.path_and_query.split('?').next().unwrap_or_default();

        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|error| ModuleError::Internal(error.to_string()))?
            .as_secs();

        let session = session::load()?;
        let session_valid = session
            .oidc_complete
            .is_some_and(|complete| now < complete.saturating_add(settings.session_ttl_secs));

        let is_websocket = header(request, "upgrade")
            .is_some_and(|value| value.eq_ignore_ascii_case(b"websocket"));
        if is_websocket && !session_valid {
            return Ok(respond_text(403, "OIDC required"));
        }

        if session_valid {
            return Ok(continue_request());
        }

        // Browsers ask for the icon on their own. Starting a login here would replace the one the
        // page itself just started.
        if path == FAVICON_PATH {
            return Ok(respond_text(401, "OIDC required"));
        }

        let callback_path = format!("{}{}/callback", call.callback_path, call.module_name);
        let redirect_url = callback_url(request, &callback_path);

        if path == callback_path {
            return callback(&settings, call, &redirect_url, now);
        }

        if let Some(refresh_token) = session.refresh_token.as_deref()
            && session.oidc_complete.is_some()
            && settings.enable_refresh
        {
            match provider::refresh(&settings.provider, &redirect_url, refresh_token) {
                Ok(new_refresh_token) => {
                    session::save(
                        &session::Session {
                            refresh_token: new_refresh_token,
                            oidc_complete: Some(now),
                        },
                        settings
                            .session_ttl_secs
                            .saturating_add(REFRESH_WINDOW_SECS),
                    )?;
                    return Ok(continue_request());
                }
                Err(_) => {
                    // A parallel request may have used this token first, and renewed the
                    // sign-in. Otherwise the token is unusable and the user logs in again.
                    let renewed = session::load()?.oidc_complete.is_some_and(|complete| {
                        now < complete.saturating_add(settings.session_ttl_secs)
                    });
                    if renewed {
                        return Ok(continue_request());
                    }
                }
            }
        }

        start_login(&settings, call, &redirect_url, &request.path_and_query, now)
    }
}

/// The cipher for the flow cookie, and the data that ties a cookie to one host and module.
fn flow_cipher(settings: &Settings<'_>, call: &RequestCall) -> (Aes256Gcm, String) {
    let key = blake3::derive_key(
        "ksbh oidc flow cookie v1",
        settings.provider.client_secret.as_bytes(),
    );

    (
        Aes256Gcm::new(&key.into()),
        format!("{}\0{}", call.request.host, call.module_name),
    )
}

/// Builds `{scheme}://{host}[:port]{callback_path}` from the request.
fn callback_url(request: &Request, callback_path: &str) -> String {
    let scheme = match request.scheme {
        Scheme::Https => "https",
        Scheme::Http => "http",
    };
    let default_port = if scheme == "https" { 443 } else { 80 };
    let authority = if request.port == 0 || request.port == default_port {
        request.host.clone()
    } else {
        format!("{}:{}", request.host, request.port)
    };

    format!("{scheme}://{authority}{callback_path}")
}

fn start_login(
    settings: &Settings<'_>,
    call: &RequestCall,
    redirect_url: &str,
    requested: &str,
    now: u64,
) -> Result<Outcome, ModuleError> {
    // A path on this site only. Browsers read `//host` and `/\host` as another site.
    let path = requested.split('?').next().unwrap_or_default();
    let same_site = requested.len() <= MAX_RETURN_PATH_BYTES
        && path.starts_with('/')
        && !path.starts_with("//")
        && !path.contains('\\')
        && !requested.contains(char::is_control);
    let redirect_to = if same_site { requested } else { "/" };

    let Ok((auth_url, flow)) = provider::start(
        &settings.provider,
        redirect_url,
        redirect_to,
        now,
        settings.enable_refresh,
    ) else {
        return Ok(respond_text(502, "OIDC provider request failed"));
    };

    let plaintext =
        rmp_serde::to_vec(&flow).map_err(|error| ModuleError::Internal(error.to_string()))?;
    let (cipher, bound_to) = flow_cipher(settings, call);
    let nonce = Aes256Gcm::generate_nonce(&mut OsRng);
    let sealed = cipher
        .encrypt(
            &nonce,
            Payload {
                msg: &plaintext,
                aad: bound_to.as_bytes(),
            },
        )
        .map_err(|error| ModuleError::Internal(error.to_string()))?;
    let value = URL_SAFE_NO_PAD.encode([&nonce[..], &sealed].concat());
    let secure = match call.request.scheme {
        Scheme::Https => "; Secure",
        Scheme::Http => "",
    };

    let mut outcome = redirect(302, &auth_url);
    if let Outcome::Respond(response) = &mut outcome {
        response.headers.push(Header {
            name: "set-cookie".to_string(),
            value: format!(
                "{FLOW_COOKIE}={value}; HttpOnly; SameSite=Lax; Max-Age={FLOW_STATE_TTL_SECS}; Path={}{}/callback{secure}",
                call.callback_path, call.module_name
            )
            .into_bytes(),
        });
    }

    Ok(outcome)
}

fn callback(
    settings: &Settings<'_>,
    call: &RequestCall,
    redirect_url: &str,
    now: u64,
) -> Result<Outcome, ModuleError> {
    let request = &call.request;
    let query = |name: &str| {
        request
            .query_parameters
            .iter()
            .find(|parameter| parameter.name == name)
            .map(|parameter| parameter.value.as_str())
    };

    let (Some(code), Some(state)) = (query("code"), query("state")) else {
        return Ok(respond_text(400, "Missing code or state parameter"));
    };

    let (cipher, bound_to) = flow_cipher(settings, call);
    let flow = request
        .cookies
        .iter()
        .filter(|cookie| cookie.name == FLOW_COOKIE)
        .find_map(|cookie| {
            let bytes = URL_SAFE_NO_PAD.decode(&cookie.value).ok()?;
            let (nonce, sealed) = bytes.split_first_chunk::<12>()?;
            let plaintext = cipher
                .decrypt(
                    &Nonce::from(*nonce),
                    Payload {
                        msg: sealed,
                        aad: bound_to.as_bytes(),
                    },
                )
                .ok()?;
            rmp_serde::from_slice::<session::Flow>(&plaintext).ok()
        });
    let Some(flow) = flow else {
        return Ok(respond_text(400, "OIDC flow state not found"));
    };

    if flow.csrf_token != state {
        return Ok(respond_text(400, "Invalid state parameter"));
    }

    if now > flow.time.saturating_add(FLOW_STATE_TTL_SECS) {
        return start_login(settings, call, redirect_url, &flow.redirect_to, now);
    }

    let refresh_token = match provider::exchange_code(&settings.provider, redirect_url, code, &flow)
    {
        Ok(refresh_token) => refresh_token,
        Err(error) => {
            ksbh_modules_sdk::log_error!("token exchange failed: {error:#}");
            return Ok(respond_text(502, "OIDC token exchange failed"));
        }
    };

    // A sign-in that can be renewed is kept past its own lifetime, or there would be nothing left
    // to renew it with when it expires.
    let refresh_token = refresh_token.filter(|_| settings.enable_refresh);
    let stored_for = match refresh_token {
        Some(_) => settings
            .session_ttl_secs
            .saturating_add(REFRESH_WINDOW_SECS),
        None => settings.session_ttl_secs,
    };
    session::renew()?;
    session::save(
        &session::Session {
            refresh_token,
            oidc_complete: Some(now),
        },
        stored_for,
    )?;

    let mut outcome = redirect(302, &flow.redirect_to);
    if let Outcome::Respond(response) = &mut outcome {
        response.headers.push(Header {
            name: "set-cookie".to_string(),
            value: format!(
                "{FLOW_COOKIE}=; HttpOnly; Max-Age=0; Path={}{}/callback",
                call.callback_path, call.module_name
            )
            .into_bytes(),
        });
    }

    Ok(outcome)
}

ksbh_modules_sdk::export_module!(Oidc);
