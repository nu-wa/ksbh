//! Operations that touch only the in-memory map. They never talk to Postgres.

use ::std::{hash::Hash, sync::atomic::Ordering};

use dashmap::mapref::entry::Entry;
use serde::de::DeserializeOwned;
use tokio::time::{Duration, Instant};

use super::{ByteSize, Charge, EncodeKey, StorageMap, StorageMapError, StoredValue};

impl<K, V> StorageMap<K, V>
where
    K: Eq + Hash,
{
    pub async fn set(
        &self,
        key: K,
        value: V,
        ttl: Option<Duration>,
    ) -> Result<Option<V>, StorageMapError>
    where
        K: Clone,
        V: ByteSize,
    {
        if let Some(ttl) = ttl
            && ttl.is_zero()
        {
            return Err(StorageMapError::InvalidTTL);
        }

        let ttl = ttl.unwrap_or(self.default_ttl).min(self.max_ttl);
        let now = Instant::now();
        let logical_expires = now.checked_add(ttl).ok_or(StorageMapError::InvalidTTL)?;
        let hot_lifetime = self.hot_ttl.min(ttl);
        let hot_expires = now
            .checked_add(hot_lifetime)
            .ok_or(StorageMapError::InvalidTTL)?;

        self.evict_for_insert(&key);

        let charge = Charge::new(&self.held_bytes, value.byte_size());
        Ok(self
            .container
            .insert(
                key,
                StoredValue {
                    charge,
                    value,
                    hot_expires_at: hot_expires,
                    logical_expires_at: logical_expires,
                    last_access: now,
                    version: self.new_version(),
                    saved: false,
                    checked_at: now,
                },
            )
            .map(|v| v.value))
    }

    /// Replaces the value of `key` with `change(current)`, or leaves it and its lifetime alone
    /// when that is `None`. The change runs while the entry is
    /// locked, so concurrent updates of one key all apply and none is lost. A value that is only in
    /// Postgres is loaded first. Not atomic across replicas.
    pub async fn update(
        &self,
        key: K,
        ttl: Option<Duration>,
        change: impl FnOnce(Option<&V>) -> Option<V>,
    ) -> Result<(), StorageMapError>
    where
        K: EncodeKey + Clone,
        V: Clone + DeserializeOwned + ByteSize,
    {
        if let Some(ttl) = ttl
            && ttl.is_zero()
        {
            return Err(StorageMapError::InvalidTTL);
        }

        // Drops a copy that another instance has deleted, which must not be changed and saved
        // again.
        if self.container.contains_key(&key) {
            self.get(&key).await;
        }
        // Whether a value that is not in memory may exist all the same.
        let may_be_stored = !self.storage.is_memory_only();

        let ttl = ttl.unwrap_or(self.default_ttl).min(self.max_ttl);
        let now = Instant::now();
        let logical_expires_at = now.checked_add(ttl).ok_or(StorageMapError::InvalidTTL)?;
        let hot_expires_at = now
            .checked_add(self.hot_ttl.min(ttl))
            .ok_or(StorageMapError::InvalidTTL)?;

        self.evict_for_insert(&key);

        loop {
            // A value that exists but is not in memory is read under the key's lock, so a `take`,
            // a `delete` or the expiry pass cannot move or remove it until the change is stored.
            let mut lock = None;
            let mut stored = None;
            if may_be_stored && !self.container.contains_key(&key) {
                lock = Some(self.key_lock(&key).lock().await);
                // An error is not "no value": inserting over it would forget what is there.
                stored = self.read_cold(&key).await?.map(|(value, _)| value);
            }

            match self.container.entry(key.clone()) {
                Entry::Occupied(mut occupied) => {
                    let entry = occupied.get_mut();
                    let current = (entry.logical_expires_at > now).then_some(&entry.value);
                    let Some(value) = change(current) else {
                        return Ok(());
                    };
                    entry.value = value;
                    entry.charge = Charge::new(&self.held_bytes, entry.value.byte_size());
                    entry.hot_expires_at = hot_expires_at;
                    entry.logical_expires_at = logical_expires_at;
                    entry.last_access = now;
                    entry.version = self.new_version();
                    entry.saved = false;
                    return Ok(());
                }
                Entry::Vacant(vacant) if !may_be_stored || lock.is_some() => {
                    let Some(value) = change(stored.as_ref()) else {
                        return Ok(());
                    };
                    vacant.insert(StoredValue {
                        charge: Charge::new(&self.held_bytes, value.byte_size()),
                        value,
                        hot_expires_at,
                        logical_expires_at,
                        last_access: now,
                        version: self.new_version(),
                        saved: false,
                        checked_at: now,
                    });
                    return Ok(());
                }
                // It left memory after the check above. Go around and take the locked path.
                Entry::Vacant(_) => {}
            }
        }
    }

    /// A write evicts first when the map is full. Evicting before the write means the entry being
    /// written is never a victim. Eviction frees 10% at once, so the sort below runs once per batch
    /// of writes. "Full" is too many entries (only a new key needs room) or too many bytes (a
    /// bigger value for an existing key needs room too).
    ///
    /// Entries that Postgres already has go first, since they can be read back. Unsaved entries are
    /// only dropped when those are not enough: without Postgres, or while Postgres is unreachable.
    pub(super) fn evict_for_insert(&self, key: &K)
    where
        K: Clone,
    {
        let bytes = self.held_bytes.load(Ordering::Relaxed);
        let entries = self.container.len();
        let needs_entry_room =
            entries >= self.memory_max_entries && !self.container.contains_key(key);
        if !needs_entry_room && bytes < self.memory_max_bytes {
            return;
        }

        let target_entries = self.memory_max_entries - self.memory_max_entries / 10;
        let target_bytes = self.memory_max_bytes - self.memory_max_bytes / 10;
        let mut by_age: Vec<((bool, Instant), K, usize)> = self
            .container
            .iter()
            .filter(|entry| entry.key() != key)
            .map(|entry| {
                let stored = entry.value();
                (
                    (!stored.saved, stored.last_access),
                    entry.key().clone(),
                    stored.charge.bytes,
                )
            })
            .collect();
        by_age.sort_unstable_by_key(|(order, _, _)| *order);

        let mut entries = entries;
        let mut bytes = bytes;
        let mut victims = 0;
        for (_, _, size) in &by_age {
            if entries <= target_entries && bytes <= target_bytes {
                break;
            }
            entries -= 1;
            bytes = bytes.saturating_sub(*size);
            victims += 1;
        }
        let lost = by_age
            .iter()
            .take(victims)
            .filter(|((unsaved, _), _, _)| *unsaved)
            .count();
        if lost > 0 && !self.storage.is_memory_only() {
            tracing::warn!(
                lost,
                "storage is full and Postgres does not have these entries yet, dropping the oldest"
            );
        }
        for (_, victim, _) in by_age.into_iter().take(victims) {
            self.container.remove(&victim);
        }
    }

    pub fn get_hot(&self, key: &K) -> Option<V>
    where
        V: Clone,
    {
        let now = Instant::now();
        // Most reads only take the shared lock. `last_access` is refreshed at most once a second,
        // or more often when `hot_ttl` is short enough for that to matter.
        {
            let entry = self.container.get(key)?;
            if entry.logical_expires_at <= now {
                return None;
            }
            let fresh = Duration::from_secs(1).min(self.hot_ttl / 8);
            if now.saturating_duration_since(entry.last_access) < fresh {
                return Some(entry.value.clone());
            }
        }

        let mut entry = self.container.get_mut(key)?;
        if entry.logical_expires_at <= now {
            return None;
        }

        entry.hot_expires_at = entry.logical_expires_at.min(
            now.checked_add(self.hot_ttl)
                .unwrap_or(entry.logical_expires_at),
        );
        entry.last_access = now;

        Some(entry.value.clone())
    }

    pub fn take_hot(&self, key: &K) -> Option<V> {
        let now = Instant::now();

        match self.container.remove(key) {
            None => None,
            Some((_, v)) => {
                if v.logical_expires_at <= now {
                    return None;
                }

                Some(v.value)
            }
        }
    }

    /// Number of entries held in the hot map, for tests.
    #[cfg(test)]
    pub(in crate::storage) fn entry_count(&self) -> usize {
        self.container.len()
    }

    /// Bytes of values held in the hot map, for tests.
    #[cfg(test)]
    pub(in crate::storage) fn held_bytes(&self) -> usize {
        self.held_bytes.load(Ordering::Relaxed)
    }
}
