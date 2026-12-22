//! Proof-of-work challenge module.
//!
//! Gives clients without a pass a proof-of-work challenge. A challenge is tied to the client's
//! address key and can be solved once. A solution gives the session a pass for 24 hours, which
//! stops working if the session is used from more than `max_addresses` addresses (default 100).
//!
//! With `browser_checks: "true"`, the challenge page also reports signs of an automated browser
//! and a solution that reports any is refused. The page runs on the client, so this only stops
//! automation that does not bother to hide.
//!
//! The configured `difficulty` goes up by one for each sign of trouble KSBH has counted for the
//! client, up to `MAX_DIFFICULTY`.

use ksbh_modules_sdk::{
    Call, Method, Module, ModuleConfig, ModuleError, ModuleMetadata, Outcome, client, config_value,
    continue_request, header, module_metadata, redirect, request_call, respond, respond_html,
    storage,
};

pub mod templates;

const POW_PATH: &str = "/pow";
const CHALLENGE_COMPLETE_KEY: &str = "challenge_complete";
const ONE_DAY_SECONDS: u64 = 86_400;
const ONE_DAY_MILLIS: u64 = ONE_DAY_SECONDS * 1_000;
const CHALLENGE_MAX_AGE_SECONDS: u64 = 300;
/// Each step is 16 times more work. The client's counters never raise the difficulty past this; a higher
/// configured `difficulty` still applies as configured.
const MAX_DIFFICULTY: usize = 6;

pub fn verify_pow(challenge: &str, nonce: u64, difficulty: usize) -> bool {
    let mut sha = <sha2::Sha256 as sha2::Digest>::new();
    sha2::Digest::update(&mut sha, format!("{}{}", challenge, nonce));
    let hash = hex::encode(sha2::Digest::finalize(sha));
    hash.starts_with(&"0".repeat(difficulty))
}

pub fn create_challenge(
    secret: &[u8; 32],
    issued_at: u64,
    effective_difficulty: usize,
    salt: u32,
    client_id: &str,
) -> ::std::string::String {
    let mut blake_hasher = blake3::Hasher::new_keyed(secret);
    blake_hasher.update(issued_at.to_string().as_bytes());
    blake_hasher.update(b".");
    blake_hasher.update(effective_difficulty.to_string().as_bytes());
    blake_hasher.update(b".");
    blake_hasher.update(salt.to_string().as_bytes());
    blake_hasher.update(b".");
    blake_hasher.update(client_id.as_bytes());

    let signature = blake_hasher.finalize();
    format!(
        "{}.{}.{}.{}",
        issued_at,
        effective_difficulty,
        salt,
        signature.to_hex()
    )
}

/// Reads the signing secret. The first 32 bytes are the key.
fn secret_key(configuration: &[ModuleConfig]) -> Result<[u8; 32], ModuleError> {
    let secret = config_value(configuration, "secret")
        .ok_or_else(|| ModuleError::InvalidConfiguration("secret is required".to_string()))?;

    secret
        .as_bytes()
        .get(..32)
        .and_then(|bytes| <[u8; 32]>::try_from(bytes).ok())
        .ok_or_else(|| {
            ModuleError::InvalidConfiguration("secret must be at least 32 bytes".to_string())
        })
}

pub struct ProofOfWork;

impl Module for ProofOfWork {
    fn metadata() -> ModuleMetadata {
        module_metadata! {
            mod_type: "proof-of-work",
            events: [BeforeRouting],
            capabilities: [Storage, Client, Clock, Logging],
            reads: [Headers, QueryParameters],
        }
    }

    fn validate_config(configuration: &[ModuleConfig]) -> Result<(), ModuleError> {
        secret_key(configuration).map(|_| ())
    }

    fn handle(call: Call) -> Result<Outcome, ModuleError> {
        let call = request_call(&call);
        let request = &call.request;
        let key = secret_key(&call.configuration)?;
        let is_get = matches!(request.method, Method::Get);
        let path = request.path_and_query.split('?').next().unwrap_or_default();
        let query = |name: &str| {
            request
                .query_parameters
                .iter()
                .find(|parameter| parameter.name == name)
                .map(|parameter| parameter.value.as_str())
        };
        let since_epoch = ::std::time::SystemTime::now()
            .duration_since(::std::time::UNIX_EPOCH)
            .map_err(|error| ModuleError::Internal(error.to_string()))?;
        let now = since_epoch.as_secs();
        let address = || {
            client::get(client::Scope::Address).ok_or_else(|| {
                ModuleError::Internal("no address counters for this client".to_string())
            })
        };

        // Challenge submission.
        if path == POW_PATH {
            if !is_get {
                return Ok(respond!(400, text: "Invalid METHOD"));
            }

            let challenge = match query("challenge") {
                Some(challenge) if !challenge.is_empty() => challenge.to_string(),
                _ => return Ok(respond!(400, text: "Invalid Form Data")),
            };

            let Some(nonce) = query("nonce").and_then(|value| value.parse::<u64>().ok()) else {
                return Ok(respond!(400, text: "Invalid Form Data"));
            };

            let parts: Vec<&str> = challenge.split('.').collect();
            let [issued_part, difficulty_part, salt_part, signature] = parts.as_slice() else {
                return Ok(respond!(400, text: "Invalid challenge format"));
            };

            let Ok(issued_at) = issued_part.parse::<u64>() else {
                return Ok(respond!(400, text: "Invalid timestamp"));
            };

            let effective_difficulty = match difficulty_part.parse::<usize>() {
                Ok(value) if value >= 1 => value,
                _ => return Ok(respond!(400, text: "Invalid difficulty")),
            };

            let Ok(salt) = salt_part.parse::<u32>() else {
                return Ok(respond!(400, text: "Invalid challenge format"));
            };

            if create_challenge(&key, issued_at, effective_difficulty, salt, &address()?.id)
                != challenge
            {
                return Ok(respond!(400, text: "Invalid signature"));
            }

            if now > issued_at + CHALLENGE_MAX_AGE_SECONDS {
                return Ok(respond!(400, text: "Challenge expired"));
            }

            if !verify_pow(&challenge, nonce, effective_difficulty) {
                return Ok(respond!(400, text: "Invalid proof"));
            }

            if config_value(&call.configuration, "browser_checks") == Some("true")
                && query("env") != Some("ok")
            {
                return Ok(respond!(403, text: "Automated browser detected"));
            }

            // Kept for as long as the challenge could still pass the age check above.
            let first_use = storage::shared_insert(
                &format!("used:{signature}"),
                &[1],
                Some((CHALLENGE_MAX_AGE_SECONDS + 1) * 1_000),
            )
            .map_err(|error| ModuleError::HostOperationFailed(format!("{error:?}")))?;
            if !first_use {
                return Ok(respond!(400, text: "Challenge already used"));
            }

            storage::session_set(
                CHALLENGE_COMPLETE_KEY,
                now.to_string().as_bytes(),
                Some(ONE_DAY_MILLIS),
            )
            .map_err(|error| ModuleError::HostOperationFailed(format!("{error:?}")))?;

            // A path on this site only. Browsers read `//host` and `/\\host` as another site.
            let target = query("redirect_to")
                .filter(|value| {
                    value.starts_with('/')
                        && !value.starts_with("//")
                        && !value.contains(|c: char| c == '\\' || c.is_control())
                })
                .unwrap_or("/");
            // The value arrived decoded. A Location header is printable ASCII, so anything else
            // is encoded again.
            let mut redirect_to = String::with_capacity(target.len());
            for byte in target.bytes() {
                if byte.is_ascii_graphic() {
                    redirect_to.push(char::from(byte));
                } else {
                    redirect_to.push_str(&format!("%{byte:02X}"));
                }
            }

            return Ok(redirect(302, &redirect_to));
        }

        // A CORS preflight never carries cookies, so it cannot have solved anything.
        if matches!(request.method, Method::Options)
            && header(request, "access-control-request-method").is_some()
        {
            return Ok(continue_request());
        }

        let completed = storage::session_get(CHALLENGE_COMPLETE_KEY)
            .map_err(|error| ModuleError::HostOperationFailed(format!("{error:?}")))?;
        let completed_at = completed
            .as_deref()
            .and_then(|value| ::std::str::from_utf8(value).ok())
            .and_then(|value| value.parse::<u64>().ok());
        if completed_at.is_some_and(|ts| now <= ts + ONE_DAY_SECONDS) {
            let max_addresses = config_value(&call.configuration, "max_addresses")
                .and_then(|value| value.parse::<u32>().ok())
                .unwrap_or(100);
            let shared = client::get(client::Scope::Session)
                .is_some_and(|session| session.distinct_addresses > f64::from(max_addresses));
            if shared {
                return Ok(respond!(403, text: "This session is used from too many addresses"));
            }

            return Ok(continue_request());
        }

        // The challenge page only makes sense in answer to a page load. Anything else comes from
        // a page that was already let in, or from a client that skipped it.
        let websocket = header(request, "upgrade")
            .is_some_and(|value| value.eq_ignore_ascii_case(b"websocket"));
        if !is_get || websocket {
            return Ok(respond!(403, text: "Proof of work required"));
        }

        let base_difficulty = config_value(&call.configuration, "difficulty")
            .and_then(|value| value.parse::<usize>().ok())
            .map(|value| value.max(1))
            .unwrap_or(4);
        let address = address()?;
        let network_requests =
            client::get(client::Scope::Network).map_or(0.0, |network| network.recent.requests);
        let signs = [
            address.history.missing_paths >= 5.0,
            address.history.client_errors >= 20.0,
            address.recent.requests >= 100.0,
            network_requests >= 1000.0,
        ];
        let effective_difficulty = base_difficulty
            .saturating_add(signs.into_iter().filter(|sign| *sign).count())
            .min(base_difficulty.max(MAX_DIFFICULTY));
        // The salt makes two challenges issued in the same second different, so one client using
        // its solution does not use up another's.
        let challenge = create_challenge(
            &key,
            now,
            effective_difficulty,
            since_epoch.subsec_nanos(),
            &address.id,
        );

        let html = templates::render_challenge(
            &challenge,
            effective_difficulty,
            POW_PATH,
            &request.path_and_query,
        )
        .map_err(|error| ModuleError::Internal(error.to_string()))?;

        Ok(respond_html(401, &html))
    }
}

ksbh_modules_sdk::export_module!(ProofOfWork);
