//! The answers of `query-cached`, kept for the few seconds the module allows. They are shared by
//! every instance of every module, which is the point: a guest instance only sees a small share of
//! the calls.

use ::std::{
    collections::HashMap,
    sync::Mutex,
    time::{Duration, Instant},
};

use ksbh_modules_runtime::ksbh::module::types::DbValue;

/// Answers kept at once. A full cache stops adding, so many different clients cannot grow it.
const MAX_ENTRIES: usize = 10_000;
/// The longest an answer may be kept, whatever the module asks for.
const MAX_AGE: Duration = Duration::from_secs(60);

struct Entry {
    rows: Vec<Vec<DbValue>>,
    expires: Instant,
}

#[derive(Default)]
pub struct QueryCache {
    /// By module, statement and parameters.
    entries: Mutex<HashMap<(String, String, String), Entry>>,
}

impl QueryCache {
    pub fn get(&self, module: &str, sql: &str, params: &[DbValue]) -> Option<Vec<Vec<DbValue>>> {
        let key = (module.to_string(), sql.to_string(), format!("{params:?}"));
        let entries = self.entries.lock().ok()?;
        let entry = entries.get(&key)?;
        (entry.expires > Instant::now()).then(|| entry.rows.clone())
    }

    pub fn put(
        &self,
        module: &str,
        sql: &str,
        params: &[DbValue],
        rows: Vec<Vec<DbValue>>,
        max_age: Duration,
    ) {
        let max_age = max_age.min(MAX_AGE);
        if max_age.is_zero() {
            return;
        }
        let key = (module.to_string(), sql.to_string(), format!("{params:?}"));
        let Ok(mut entries) = self.entries.lock() else {
            return;
        };
        if entries.len() >= MAX_ENTRIES && !entries.contains_key(&key) {
            return;
        }
        let expires = Instant::now() + max_age;
        entries.insert(key, Entry { rows, expires });
    }

    /// Drops what a module's change may have made stale.
    pub fn forget(&self, module: &str) {
        if let Ok(mut entries) = self.entries.lock() {
            entries.retain(|(name, _sql, _params), _entry| name != module);
        }
    }

    /// Drops the answers that ran out.
    pub fn expire(&self) {
        if let Ok(mut entries) = self.entries.lock() {
            let now = Instant::now();
            entries.retain(|_key, entry| entry.expires > now);
        }
    }
}
