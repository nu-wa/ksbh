//! Bans clients that request a path no visitor has a reason to request, and keeps the bans in its
//! own database, so they survive a restart and every KSBH on the
//! same Postgres enforces them.
//!
//! Every request from a banned address gets a 403. The first request to the `trap` path bans the
//! address and gets a 403 too. An operator lifts a ban by deleting its row from the `bans` table
//! in the module's schema.
//!
//! Configuration:
//! - `trap`: the path that bans whoever requests it, for example `/wp-login.php`. Required.
//! - `on_error`: `open` or `closed`. What to do when the database cannot be used. Required.
//! - `ban_seconds`: how long a ban lasts. A day by default.
//!
//! The check of a request is cached for a few seconds, so a ban made on another KSBH, or lifted by
//! hand, takes up to five seconds to show on this one.
//!
//! IPv6 clients are banned by their /64, since one client usually has all of it.

use ::std::net::Ipv6Addr;

use ksbh_modules_sdk::{
    Call, DatabaseError, DbValue, Module, ModuleConfig, ModuleError, ModuleMetadata, Outcome,
    config_value, continue_request, database, database_write, log_warn, module_metadata,
    request_call, respond,
};

const DEFAULT_BAN_SECONDS: u32 = 86_400;
/// How long the answer "banned or not" for an address is reused. A ban made on another KSBH, or
/// lifted by deleting its row, takes this long to show here.
const CACHE_SECONDS: u32 = 5;

pub struct BanList;

impl Module for BanList {
    fn metadata() -> ModuleMetadata {
        module_metadata! {
            mod_type: "ban-list",
            events: [BeforeRouting],
            capabilities: [Database, DatabaseWrite, Logging],
            reads: [],
        }
    }

    fn validate_config(configuration: &[ModuleConfig]) -> Result<(), ModuleError> {
        if !config_value(configuration, "trap").is_some_and(|trap| trap.starts_with('/')) {
            return Err(ModuleError::InvalidConfiguration(
                "trap must be a path starting with /".into(),
            ));
        }
        if !matches!(
            config_value(configuration, "on_error"),
            Some("open" | "closed")
        ) {
            return Err(ModuleError::InvalidConfiguration(
                "on_error must be `open` or `closed`".into(),
            ));
        }
        if let Some(seconds) = config_value(configuration, "ban_seconds")
            && !seconds.parse::<u32>().is_ok_and(|seconds| seconds > 0)
        {
            return Err(ModuleError::InvalidConfiguration(
                "ban_seconds must be a whole number above 0".into(),
            ));
        }
        Ok(())
    }

    fn handle(call: Call) -> Result<Outcome, ModuleError> {
        let call = request_call(&call);
        let address = DbValue::Text(match call.request.client_ip.parse::<Ipv6Addr>() {
            Ok(v6) if v6.to_ipv4_mapped().is_none() => {
                let [a, b, c, d, ..] = v6.segments();
                format!("{}/64", Ipv6Addr::new(a, b, c, d, 0, 0, 0, 0))
            }
            _ => call.request.client_ip.clone(),
        });
        let seconds = config_value(&call.configuration, "ban_seconds")
            .and_then(|value| value.parse::<u32>().ok())
            .unwrap_or(DEFAULT_BAN_SECONDS);
        let path = call
            .request
            .path_and_query
            .split('?')
            .next()
            .unwrap_or_default();
        let trapped = config_value(&call.configuration, "trap") == Some(path);

        let outcome = || -> Result<bool, String> {
            if !trapped {
                // The usual request: no write, and the answer for this address may be a few
                // seconds old. A trap request on this KSBH drops it at once.
                match database::query_cached(
                    "SELECT 1 FROM bans WHERE address = $1 AND banned_until > now()",
                    ::std::slice::from_ref(&address),
                    CACHE_SECONDS,
                ) {
                    Ok(rows) => return Ok(!rows.is_empty()),
                    // The first request ever: there is no table yet.
                    Err(DatabaseError::InvalidStatement(_)) => {}
                    Err(error) => return Err(format!("{error:?}")),
                }
            }
            // Safe to repeat: the table is created once and kept. Another pod may be creating it
            // at this moment, so a failure counts only if the statement after it fails too.
            let created = database_write::execute(
                "CREATE TABLE IF NOT EXISTS bans \
                 (address text PRIMARY KEY, banned_until timestamptz NOT NULL)",
                &[],
            );
            if trapped {
                database_write::execute(
                    "INSERT INTO bans VALUES ($1, now() + ($2::text || ' seconds')::interval) \
                     ON CONFLICT (address) DO UPDATE SET banned_until = EXCLUDED.banned_until",
                    &[address.clone(), DbValue::Text(seconds.to_string())],
                )
                .map_err(|error| format!("{error:?} (creating the table: {created:?})"))?;
                return Ok(true);
            }
            let rows = database::query(
                "SELECT 1 FROM bans WHERE address = $1 AND banned_until > now()",
                ::std::slice::from_ref(&address),
            )
            .map_err(|error| format!("{error:?} (creating the table: {created:?})"))?;
            Ok(!rows.is_empty())
        };

        match outcome() {
            Ok(true) => Ok(respond(403, Vec::new())),
            Ok(false) => Ok(continue_request()),
            Err(error) => {
                log_warn!("ban-list: the database failed: {error}");
                if config_value(&call.configuration, "on_error") == Some("open") {
                    Ok(continue_request())
                } else {
                    Ok(respond(403, Vec::new()))
                }
            }
        }
    }
}

ksbh_modules_sdk::export_module!(BanList);
