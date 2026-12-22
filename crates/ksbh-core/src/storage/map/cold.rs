//! Operations that read or remove values in Postgres, and fall back to Postgres on a hot-cache miss.

use ::std::{hash::Hash, sync::atomic::Ordering};

use dashmap::mapref::entry::Entry;
use serde::de::DeserializeOwned;
use tokio::time::{Duration, Instant};

use crate::storage::{READ, REMOVE, StorageError, TAKE};

use super::{ByteSize, Charge, EncodeKey, StorageMap, StorageMapError, StoredValue};

impl<K, V> StorageMap<K, V>
where
    K: Eq + Hash,
{
    pub async fn get(&self, key: &K) -> Option<V>
    where
        K: EncodeKey + Clone,
        V: Clone + DeserializeOwned + ByteSize,
    {
        // The version of a copy in memory that is due to be checked against Postgres. It is
        // marked as checked right away, so requests arriving meanwhile do not all ask.
        let due = (!self.storage.is_memory_only())
            .then(|| {
                let mut entry = self.container.get_mut(key).filter(|entry| {
                    entry.saved && entry.checked_at.elapsed() >= self.revalidate_after
                })?;
                entry.checked_at = Instant::now();
                Some(entry.version)
            })
            .flatten();
        if let Some(version) = due {
            match self.read_cold(key).await {
                Ok(Some((value, remaining))) => {
                    if let Some(mut entry) = self.container.get_mut(key)
                        && entry.version == version
                    {
                        entry.charge = Charge::new(&self.held_bytes, value.byte_size());
                        entry.value = value;
                        if let Some(logical_expires_at) = Instant::now().checked_add(remaining) {
                            entry.logical_expires_at = logical_expires_at;
                        }
                    }
                }
                // Deleted, taken or expired elsewhere. A value set here meanwhile stays.
                Ok(None) => {
                    self.container
                        .remove_if(key, |_, entry| entry.version == version);
                }
                // Postgres is away: the copy in memory is the best there is.
                Err(_error) => {}
            }
        }

        if let Some(hot) = self.get_hot(key) {
            return Some(hot);
        }

        let removals_before = self.removals.load(Ordering::Acquire);
        let (value, remaining) = self.read_cold(key).await.ok().flatten()?;

        let now = Instant::now();

        let logical_expires_at = now.checked_add(remaining)?;
        let hot_expires_at = now.checked_add(self.hot_ttl.min(remaining))?;
        // The stripe lock covers only this in-memory insert, never the Postgres read above. A `take`
        // holds it across its Postgres removal, so either this insert happens before that removal and
        // is removed with it, or the removal count has already moved and the value is not cached.
        let _lock = self.key_lock(key).lock().await;
        if self.removals.load(Ordering::Acquire) != removals_before {
            return Some(value);
        }
        // Not inside the `entry` call below: eviction walks the whole map.
        self.evict_for_insert(key);

        Some(match self.container.entry(key.clone()) {
            // A value written while Postgres was being read is newer than what Postgres returned.
            Entry::Occupied(occupied) => occupied.get().value.clone(),
            Entry::Vacant(vacant) => {
                vacant.insert(StoredValue {
                    charge: Charge::new(&self.held_bytes, value.byte_size()),
                    value: value.clone(),
                    hot_expires_at,
                    logical_expires_at,
                    last_access: now,
                    version: self.new_version(),
                    saved: true,
                    checked_at: now,
                });
                value
            }
        })
    }

    /// Reads a value and its remaining lifetime from Postgres, without touching the memory map.
    /// `Ok(None)` is Postgres saying there is none, an error is Postgres not saying.
    pub(super) async fn read_cold(&self, key: &K) -> Result<Option<(V, Duration)>, StorageMapError>
    where
        K: EncodeKey,
        V: DeserializeOwned,
    {
        if self.failed_deletes.contains(key) {
            return Ok(None);
        }

        let encoded_key = key.encode()?;
        let row = async {
            let client = self.storage.connection().await?;
            self.storage.query_opt(&client, READ, &[&encoded_key]).await
        }
        .await
        .inspect_err(|e| tracing::error!("Postgres error: {e}"))?;

        let Some(row) = row else {
            return Ok(None);
        };
        let remaining: i64 = row.try_get(1).map_err(StorageError::from)?;
        if remaining <= 0 {
            return Ok(None);
        }
        let value: &[u8] = row.try_get(0).map_err(StorageError::from)?;
        let value = rmp_serde::from_slice::<V>(value)
            .inspect_err(|e| tracing::error!(?e, "failed to decode stored value"))?;
        Ok(Some((
            value,
            Duration::from_millis(remaining.unsigned_abs()),
        )))
    }

    pub async fn delete(&self, key: &K)
    where
        K: EncodeKey + Clone,
    {
        let _lock = self.key_lock(key).lock().await;

        if !self.storage.is_memory_only() {
            match key.encode() {
                Ok(encoded_key) => {
                    let removed = match self.storage.connection().await {
                        Ok(client) => self.storage.execute(&client, REMOVE, &[&encoded_key]).await,
                        Err(error) => Err(error),
                    };
                    if let Err(e) = removed {
                        tracing::error!(%e, "failed to delete stored value, will retry");
                        self.failed_deletes.insert(key.clone());
                    }
                }
                Err(e) => tracing::error!(?e, "failed to encode storage key"),
            }
        }

        // After Postgres and before the memory removal: see `removals`.
        self.removals.fetch_add(1, Ordering::AcqRel);
        self.container.remove(key);
    }

    pub async fn take(&self, key: &K) -> Result<Option<V>, StorageMapError>
    where
        K: EncodeKey,
        V: DeserializeOwned + Clone,
    {
        let _lock = self.key_lock(key).lock().await;

        if self.storage.is_memory_only() || self.failed_deletes.contains(key) {
            return Ok(self.take_hot(key));
        }

        let encoded_key = key.encode()?;
        let now = Instant::now();

        let hot = {
            self.container.get(key).map(|entry| {
                (
                    entry.value.clone(),
                    entry.logical_expires_at,
                    entry.version,
                    entry.saved,
                )
            })
        };

        // Only a value Postgres does not have yet may be taken from memory alone: another
        // instance may already have taken a saved one.
        let client = match self.storage.connection().await {
            Ok(client) => client,
            Err(_error) if matches!(hot, Some((.., false))) => return Ok(self.take_hot(key)),
            Err(error) => return Err(error.into()),
        };

        if let Some((value, logical_expires_at, version, false)) = hot {
            // Postgres may hold an older value of the key, which must not come back.
            self.storage
                .execute(&client, REMOVE, &[&encoded_key])
                .await?;

            self.removals.fetch_add(1, Ordering::AcqRel);
            // Only the version that was read is removed. A `set` that landed meanwhile stays.
            self.container
                .remove_if(key, |_, entry| entry.version == version);

            if logical_expires_at <= now {
                return Ok(None);
            }

            return Ok(Some(value));
        }

        let row = self
            .storage
            .query_opt(&client, TAKE, &[&encoded_key])
            .await?;

        self.removals.fetch_add(1, Ordering::AcqRel);
        if let Some((.., version, _)) = hot {
            self.container
                .remove_if(key, |_, entry| entry.version == version);
        }

        let Some(row) = row else {
            return Ok(None);
        };
        if !row.try_get::<_, bool>(1).map_err(StorageError::from)? {
            return Ok(None);
        }
        let value: &[u8] = row.try_get(0).map_err(StorageError::from)?;
        Ok(Some(rmp_serde::from_slice(value)?))
    }
}
