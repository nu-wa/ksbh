use ksbh_modules_sdk::{ModuleError, storage};

const SESSION_KEY: &str = "session";

#[derive(serde::Serialize, serde::Deserialize, Default)]
pub struct Session {
    pub refresh_token: Option<String>,
    pub oidc_complete: Option<u64>,
}

#[derive(serde::Serialize, serde::Deserialize)]
pub struct Flow {
    pub nonce: String,
    pub pkce_verifier: String,
    pub redirect_to: String,
    pub csrf_token: String,
    pub time: u64,
}

fn storage_failed(error: impl ::std::fmt::Debug) -> ModuleError {
    ModuleError::HostOperationFailed(format!("{error:?}"))
}

/// Returns the stored session, or an empty one when none exists.
/// Corrupt data is an error, not an empty session.
pub fn load() -> Result<Session, ModuleError> {
    let Some(bytes) = storage::session_get(SESSION_KEY).map_err(storage_failed)? else {
        return Ok(Session::default());
    };

    rmp_serde::from_slice(&bytes)
        .map_err(|error| ModuleError::Internal(format!("corrupt OIDC session: {error}")))
}

pub fn save(session: &Session, ttl_secs: u64) -> Result<(), ModuleError> {
    let bytes =
        rmp_serde::to_vec(session).map_err(|error| ModuleError::Internal(error.to_string()))?;

    storage::session_set(SESSION_KEY, &bytes, Some(ttl_secs.saturating_mul(1_000)))
        .map_err(storage_failed)
}

/// Moves the client to a new session id, so a session id known before the login (for example one
/// planted in the browser by someone else) does not become a signed-in one.
pub fn renew() -> Result<(), ModuleError> {
    storage::session_delete(SESSION_KEY).map_err(storage_failed)?;
    storage::session_renew().map_err(storage_failed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flow_round_trips_through_msgpack() {
        let flow = Flow {
            nonce: "nonce".into(),
            pkce_verifier: "verifier".into(),
            redirect_to: "/dashboard".into(),
            csrf_token: "csrf".into(),
            time: 1_717_800_000,
        };

        let bytes = rmp_serde::to_vec(&flow).expect("serialize flow");
        let decoded: Flow = rmp_serde::from_slice(&bytes).expect("deserialize flow");

        assert_eq!(decoded.redirect_to, "/dashboard");
        assert_eq!(decoded.csrf_token, "csrf");
        assert_eq!(decoded.time, 1_717_800_000);
    }
}
