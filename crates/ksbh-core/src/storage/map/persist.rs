//! Moves entries from memory to Postgres: the periodic expiry pass, and the save that also runs at
//! shutdown.

use ::std::hash::Hash;

use deadpool_postgres::Object;
use serde::Serialize;
use tokio::time::{Duration, Instant};

use crate::storage::{REMOVE, REMOVE_EXPIRED, Storage, WRITE};

use super::{EncodeKey, StorageMap};

/// Writes one value to Postgres with its remaining logical TTL. Returns false when the value was
/// not written. The failure is logged, and the caller decides what to do with the entry.
async fn write_cold<V: Serialize>(
    storage: &Storage,
    client: &Object,
    encoded_key: &[u8],
    value: &V,
    remaining: Duration,
) -> bool {
    let encoded = match rmp_serde::to_vec(value) {
        Ok(encoded) => encoded,
        Err(e) => {
            tracing::error!(?e, "failed to encode stored value");
            return false;
        }
    };
    let milliseconds = i64::try_from(remaining.as_millis().max(1)).unwrap_or(i64::MAX);

    match storage
        .execute(client, WRITE, &[&encoded_key, &encoded, &milliseconds])
        .await
    {
        Ok(_) => true,
        Err(e) => {
            tracing::error!(%e, "failed to write stored value");
            false
        }
    }
}

impl<K, V> StorageMap<K, V>
where
    K: Eq + Hash,
{
    pub async fn expire_hot_entries(&self)
    where
        K: EncodeKey + Clone,
        V: Clone + Serialize,
    {
        let now = Instant::now();
        // Only keys and times are collected. A value is copied just before it is written, so the
        // pass never holds a copy of every value at once.
        let expired: Vec<(K, u64, Instant, Instant)> = self
            .container
            .iter()
            .filter(|entry| entry.value().hot_expires_at <= now)
            .map(|entry| {
                let stored = entry.value();
                (
                    entry.key().clone(),
                    stored.version,
                    stored.hot_expires_at,
                    stored.logical_expires_at,
                )
            })
            .collect();

        let client = self.storage.connection().await.ok();
        if let Some(client) = &client
            && let Err(e) = self.storage.execute(client, REMOVE_EXPIRED, &[]).await
        {
            tracing::error!(%e, "failed to remove expired values");
        }

        for (k, version, hot_expires_at, logical_expires_at) in expired {
            let now = Instant::now();
            let encoded_key = match k.encode() {
                Ok(encoded_key) => encoded_key,
                Err(e) => {
                    tracing::error!(?e, "failed to encode Postgres key");
                    continue;
                }
            };

            // Keeps a concurrent `take` or `delete` of this key from interleaving with the write.
            let _lock = self.key_lock(&k).lock().await;

            // The entry may have been taken, deleted or replaced while this pass waited.
            let Some(saved) = self
                .container
                .get(&k)
                .filter(|entry| entry.version == version)
                .map(|entry| entry.saved)
            else {
                continue;
            };

            // Postgres already has it, or another replica has removed it from there since. Writing it
            // again would bring a deleted session back.
            if saved {
                self.container.remove_if(&k, |_, entry| {
                    entry.saved
                        && entry.hot_expires_at == hot_expires_at
                        && entry.logical_expires_at == logical_expires_at
                });
                continue;
            }

            if logical_expires_at <= now {
                if let Some(client) = &client
                    && let Err(e) = self.storage.execute(client, REMOVE, &[&encoded_key]).await
                {
                    tracing::error!(%e, "failed to delete stored value");
                }

                self.container.remove_if(&k, |_, entry| {
                    entry.hot_expires_at == hot_expires_at
                        && entry.logical_expires_at == logical_expires_at
                });

                continue;
            }

            // Without a connection the entry stays in memory until Postgres is reachable again.
            let Some(client) = &client else {
                continue;
            };

            let Some(value) = self
                .container
                .get(&k)
                .filter(|entry| entry.version == version)
                .map(|entry| entry.value.clone())
            else {
                continue;
            };
            let remaining = logical_expires_at - now;
            if !write_cold(&self.storage, client, &encoded_key, &value, remaining).await {
                continue;
            }
            self.failed_deletes.remove(&k);

            self.container.remove_if(&k, |_, entry| {
                entry.hot_expires_at == hot_expires_at
                    && entry.logical_expires_at == logical_expires_at
            });
        }
    }

    /// Writes the entries that Postgres does not have yet, so a crash loses seconds of writes and not
    /// everything since the last expiry pass. A failed write ends the pass: the next one retries.
    pub async fn save_new_entries(&self)
    where
        K: EncodeKey + Clone,
        V: Clone + Serialize,
    {
        let Ok(client) = self.storage.connection().await else {
            return;
        };

        let failed: Vec<K> = self.failed_deletes.iter().map(|k| k.clone()).collect();
        for k in failed {
            let encoded_key = match k.encode() {
                Ok(encoded_key) => encoded_key,
                Err(e) => {
                    tracing::error!(?e, "failed to encode Postgres key");
                    continue;
                }
            };

            let _lock = self.key_lock(&k).lock().await;
            if !self.failed_deletes.contains(&k) {
                continue;
            }
            if let Err(e) = self.storage.execute(&client, REMOVE, &[&encoded_key]).await {
                tracing::error!(%e, "failed to delete stored value, will retry");
                return;
            }
            self.failed_deletes.remove(&k);
        }

        let unsaved: Vec<(K, u64, Instant)> = self
            .container
            .iter()
            .filter(|entry| !entry.value().saved)
            .map(|entry| {
                let stored = entry.value();
                (
                    entry.key().clone(),
                    stored.version,
                    stored.logical_expires_at,
                )
            })
            .collect();

        for (k, version, logical_expires_at) in unsaved {
            let encoded_key = match k.encode() {
                Ok(encoded_key) => encoded_key,
                Err(e) => {
                    tracing::error!(?e, "failed to encode Postgres key");
                    continue;
                }
            };

            // Under the key's lock, so a value that `take` or `delete` removed is not written back.
            let _lock = self.key_lock(&k).lock().await;
            let now = Instant::now();
            let Some(value) = self
                .container
                .get(&k)
                .filter(|entry| entry.version == version)
                .map(|entry| entry.value.clone())
            else {
                continue;
            };
            if logical_expires_at <= now {
                continue;
            }

            let remaining = logical_expires_at - now;
            if !write_cold(&self.storage, &client, &encoded_key, &value, remaining).await {
                return;
            }
            self.failed_deletes.remove(&k);

            // A value set while this one was being written stays unsaved.
            if let Some(mut entry) = self.container.get_mut(&k)
                && entry.version == version
            {
                entry.saved = true;
            }
        }
    }
}
