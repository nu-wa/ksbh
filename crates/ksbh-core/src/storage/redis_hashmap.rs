//! A very naive attempt at keeping some values in memory and storing them into Redis after memory TTL expires.

use ksbh_types::KsbhMap;

/// Hot/cold cache with Redis persistence.
///
/// - Hot cache: in-memory with TTL (default 1 hour)
/// - Cold cache: Redis with separate TTL (default 24 hours)
#[derive(Clone)]
pub struct RedisHashMap<K: ::std::cmp::Eq + ::std::hash::Hash, V> {
    ttl: tokio::time::Duration,
    redis_ttl: tokio::time::Duration,
    container: crate::KsbhArc<KsbhMap<K, StoredValue<V>>>,
    redis_connection: Option<crate::KsbhArc<super::Storage>>,
}

/// A value stored in the hot cache with expiration time.
#[derive(Debug, Clone)]
pub struct StoredValue<V> {
    expires: tokio::time::Instant,
    value: V,
}

impl<K: ::std::cmp::Eq + ::std::hash::Hash, V> ::std::fmt::Debug for RedisHashMap<K, V> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "ttl: {:?}, redis_ttl: {:?}", self.ttl, self.redis_ttl)
    }
}

impl<V: Clone> StoredValue<V> {
    pub fn inner(&self) -> V {
        self.value.clone()
    }
}

impl<K, V> RedisHashMap<K, V>
where
    K: serde::de::DeserializeOwned
        + serde::Serialize
        + ::std::cmp::Eq
        + ::std::hash::Hash
        + Clone
        + Send
        + Sync
        + 'static
        + ::std::fmt::Debug,
    V: serde::de::DeserializeOwned
        + serde::Serialize
        + Clone
        + Send
        + Sync
        + 'static
        + ::std::fmt::Debug,
{
    /// Creates a new RedisHashMap.
    ///
    /// - `ttl`: Hot cache TTL (defaults to 1 hour)
    /// - `redis_ttl`: Cold cache TTL for Redis persistence (defaults to 24 hours)
    pub fn new(
        ttl: Option<tokio::time::Duration>,
        redis_ttl: Option<tokio::time::Duration>,
        redis_connection: Option<crate::KsbhArc<super::Storage>>,
    ) -> Self {
        Self {
            ttl: ttl.unwrap_or(tokio::time::Duration::from_hours(1)),
            redis_ttl: redis_ttl.unwrap_or(tokio::time::Duration::from_hours(24)),
            redis_connection,
            container: crate::KsbhArc::new(KsbhMap::new()),
        }
    }

    pub fn storage(&self) -> Option<&crate::KsbhArc<super::Storage>> {
        self.redis_connection.as_ref()
    }

    pub fn get_hot(&self, key: &K) -> Option<dashmap::mapref::one::RefMut<'_, K, StoredValue<V>>> {
        let now = tokio::time::Instant::now();

        if let Some(mut v) = self.container.get_mut(key)
            && v.expires > now
        {
            v.expires = now + self.ttl;
            return Some(v);
        }

        self.container.remove(key);
        None
    }

    pub fn get_hot_sync(&self, key: &K) -> Option<V> {
        let now = tokio::time::Instant::now();

        if let Some(v) = self.container.get(key) {
            if v.expires > now {
                return Some(v.value.clone());
            }
            drop(v);
            self.container.remove(key);
        }
        None
    }

    /// Synchronously checks hot cache first, then cold (Redis) cache.
    ///
    /// If found in cold cache, promotes value to hot cache.
    pub fn get_hot_or_cold_sync(&self, key: &K) -> Option<V> {
        if let Some(v) = self.get_hot_sync(key) {
            return Some(v);
        }

        if let Some(v) = self.get_redis_sync(key) {
            self.set_sync(key.clone(), v.clone());
            return Some(v);
        }

        None
    }

    pub fn get_cold(&self, key: K) -> Option<dashmap::mapref::one::RefMut<'_, K, StoredValue<V>>> {
        let now = tokio::time::Instant::now();

        if let Some(mut v) = self.container.get_mut(&key)
            && v.expires > now
        {
            v.expires = now + self.ttl;
            return Some(v);
        }

        self.container.remove(&key);

        if let Some(redis) = self.redis_connection.clone()
            && let Ok(mut conn) = redis.get_redis()
        {
            let key_bytes = rmp_serde::to_vec(&key).ok()?;
            let raw_data: Option<Vec<u8>> = redis::cmd("GET")
                .arg(&key_bytes)
                .query::<Option<Vec<u8>>>(&mut *conn)
                .ok()
                .flatten();

            if let Some(bytes) = raw_data
                && let Ok(decoded) = rmp_serde::from_slice::<V>(&bytes)
            {
                let value = StoredValue {
                    expires: tokio::time::Instant::now() + self.ttl,
                    value: decoded,
                };
                self.container.insert(key.clone(), value);

                return self.container.get_mut(&key);
            }
        }

        None
    }

    pub fn upsert(&self, key: K, value: V) -> Option<StoredValue<V>> {
        self.container.insert(
            key,
            StoredValue {
                value,
                expires: tokio::time::Instant::now() + self.ttl,
            },
        )
    }

    pub fn get_sync(&self, key: &K) -> Option<V> {
        let now = tokio::time::Instant::now();

        if let Some(v) = self.container.get(key) {
            if v.expires > now {
                return Some(v.value.clone());
            }
            drop(v);
            self.container.remove(key);
        }
        None
    }

    pub fn set_sync(&self, key: K, value: V) -> Option<V> {
        self.container
            .insert(
                key,
                StoredValue {
                    value,
                    expires: tokio::time::Instant::now() + self.ttl,
                },
            )
            .map(|old| old.value)
    }

    pub fn set_with_ttl_sync(&self, key: K, value: V, ttl_secs: u64) -> Option<V> {
        let ttl = tokio::time::Duration::from_secs(ttl_secs);
        self.container
            .insert(
                key,
                StoredValue {
                    value,
                    expires: tokio::time::Instant::now() + ttl,
                },
            )
            .map(|old| old.value)
    }

    pub fn remove_sync(&self, key: &K) {
        self.container.remove(key);
    }

    pub fn get_redis_sync(&self, key: &K) -> Option<V> {
        let redis = self.redis_connection.as_ref()?;

        let mut conn = redis.get_redis().ok()?;
        let key_bytes = rmp_serde::to_vec(key).ok()?;
        let raw_data: Option<Vec<u8>> = redis::cmd("GET")
            .arg(&key_bytes)
            .query::<Option<Vec<u8>>>(&mut *conn)
            .ok()
            .flatten();

        if let Some(bytes) = raw_data {
            rmp_serde::from_slice::<V>(&bytes).ok()
        } else {
            None
        }
    }

    pub fn set_redis(&self, key: &K, value: &V) -> bool {
        let redis = match self.redis_connection.as_ref() {
            Some(r) => r,
            None => return false,
        };
        let redis_ttl = self.redis_ttl.as_secs();

        let mut conn = match redis.get_redis() {
            Ok(c) => c,
            Err(_) => return false,
        };
        let key_bytes = match rmp_serde::to_vec(key) {
            Ok(k) => k,
            Err(_) => return false,
        };
        let encoded = match rmp_serde::to_vec(value) {
            Ok(v) => v,
            Err(_) => return false,
        };
        redis::cmd("SETEX")
            .arg(&key_bytes)
            .arg(redis_ttl)
            .arg(&encoded)
            .query::<()>(&mut *conn)
            .is_ok()
    }

    pub fn set_redis_with_ttl(&self, key: &K, value: &V, ttl_secs: u64) -> bool {
        let redis = match self.redis_connection.as_ref() {
            Some(r) => r,
            None => return false,
        };

        let mut conn = match redis.get_redis() {
            Ok(c) => c,
            Err(_) => return false,
        };
        let key_bytes = match rmp_serde::to_vec(key) {
            Ok(k) => k,
            Err(_) => return false,
        };
        let encoded = match rmp_serde::to_vec(value) {
            Ok(v) => v,
            Err(_) => return false,
        };
        redis::cmd("SETEX")
            .arg(&key_bytes)
            .arg(ttl_secs)
            .arg(&encoded)
            .query::<()>(&mut *conn)
            .is_ok()
    }

    pub fn remove_redis_sync(&self, key: &K) -> bool {
        let redis = match self.redis_connection.as_ref() {
            Some(r) => r,
            None => return false,
        };

        let mut conn = match redis.get_redis() {
            Ok(c) => c,
            Err(_) => return false,
        };
        let key_bytes = match rmp_serde::to_vec(key) {
            Ok(k) => k,
            Err(_) => return false,
        };
        redis::cmd("DEL")
            .arg(&key_bytes)
            .query::<i32>(&mut *conn)
            .map(|n| n > 0)
            .unwrap_or(false)
    }

    pub async fn get_redis_async(&self, key: &K) -> Option<V>
    where
        V: serde::de::DeserializeOwned,
    {
        let storage = self.redis_connection.as_ref()?;
        let mut conn = storage.get_redis_async().ok()?;
        let key_bytes = rmp_serde::to_vec(key).ok()?;
        let raw: Option<Vec<u8>> = redis::cmd("GET")
            .arg(&key_bytes)
            .query_async(&mut conn)
            .await
            .ok()
            .flatten();
        raw.and_then(|bytes| rmp_serde::from_slice(&bytes).ok())
    }

    pub async fn set_redis_async_with_ttl(&self, key: &K, value: &V, ttl_secs: u64) -> bool
    where
        V: serde::Serialize,
    {
        let storage = match self.redis_connection.as_ref() {
            Some(s) => s,
            None => return false,
        };
        let mut conn = match storage.get_redis_async() {
            Ok(c) => c,
            Err(_) => return false,
        };
        let key_bytes = match rmp_serde::to_vec(key) {
            Ok(k) => k,
            Err(_) => return false,
        };
        let encoded = match rmp_serde::to_vec(value) {
            Ok(v) => v,
            Err(_) => return false,
        };
        redis::cmd("SETEX")
            .arg(&key_bytes)
            .arg(ttl_secs)
            .arg(&encoded)
            .query_async::<()>(&mut conn)
            .await
            .is_ok()
    }

    pub fn get_hash_field_sync(&self, key: &K, field: &str) -> Option<u32> {
        let key_bytes = match rmp_serde::to_vec(key) {
            Ok(k) => k,
            Err(_) => return None,
        };
        self.get_hash_field_by_key_bytes_sync(&key_bytes, field)
    }

    pub fn get_hash_all_sync(&self, key: &K) -> Option<(u32, u32)> {
        let redis = self.redis_connection.as_ref()?;

        let mut conn = redis.get_redis().ok()?;
        let key_bytes = rmp_serde::to_vec(key).ok()?;

        let result: Option<Vec<(Vec<u8>, i64)>> =
            redis::cmd("HGETALL").arg(&key_bytes).query(&mut *conn).ok();

        match result {
            Some(items) => {
                let mut good = 0u32;
                let mut bad = 0u32;
                for (field, value) in items {
                    let field_str = String::from_utf8_lossy(&field);
                    match field_str.as_ref() {
                        "good" => good = value as u32,
                        "bad" => bad = value as u32,
                        _ => {}
                    }
                }
                if good > 0 || bad > 0 {
                    Some((good, bad))
                } else {
                    None
                }
            }
            None => None,
        }
    }

    pub fn get_hash_field_by_key_bytes_sync(&self, key_bytes: &[u8], field: &str) -> Option<u32> {
        let redis = self.redis_connection.as_ref()?;

        let mut conn = redis.get_redis().ok()?;

        redis::cmd("HGET")
            .arg(key_bytes)
            .arg(field)
            .query::<Option<i64>>(&mut *conn)
            .ok()
            .flatten()
            .map(|v| v as u32)
    }

    pub fn get_hash_all_by_key_bytes_sync(&self, key_bytes: &[u8]) -> Option<(u32, u32)> {
        let redis = self.redis_connection.as_ref()?;

        let mut conn = redis.get_redis().ok()?;

        let result: Option<Vec<(Vec<u8>, i64)>> =
            redis::cmd("HGETALL").arg(key_bytes).query(&mut *conn).ok();

        match result {
            Some(items) => {
                let mut good = 0u32;
                let mut bad = 0u32;
                for (field, value) in items {
                    let field_str = String::from_utf8_lossy(&field);
                    match field_str.as_ref() {
                        "good" => good = value as u32,
                        "bad" => bad = value as u32,
                        _ => {}
                    }
                }
                if good > 0 || bad > 0 {
                    Some((good, bad))
                } else {
                    None
                }
            }
            None => None,
        }
    }

    /// Spawns a background task that periodically persists expired hot values to Redis.
    ///
    /// Runs until the returned JoinHandle is dropped.
    pub async fn watch(&self, interval: tokio::time::Duration) -> tokio::task::JoinHandle<()> {
        let redis_conn = self.redis_connection.clone();
        let redis_ttl = self.redis_ttl;
        let container = self.container.clone();

        tokio::task::spawn(async move {
            let mut interval_timer = tokio::time::interval(interval);

            loop {
                interval_timer.tick().await;

                if let Some(redis) = redis_conn.clone()
                    && let Ok(mut conn) = redis.get_redis()
                {
                    let now = tokio::time::Instant::now();
                    let mut to_store = Vec::new();

                    container.retain(|key, value| {
                        if value.expires <= now {
                            to_store.push((key.clone(), value.value.clone()));
                            false
                        } else {
                            true
                        }
                    });

                    if !to_store.is_empty() {
                        tracing::debug!("storing: {:?}", to_store);
                        for (k, v) in to_store {
                            if let Ok(encoded) = rmp_serde::to_vec(&v)
                                && let Ok(encoded_key) = rmp_serde::to_vec(&k)
                                && let Err(e) = redis::cmd("SETEX")
                                    .arg(&encoded_key)
                                    .arg(redis_ttl.as_secs())
                                    .arg(encoded)
                                    .query::<()>(&mut *conn)
                            {
                                tracing::error!("Error when redis and shit: {:?}", e);
                            }
                        }
                    }
                } else {
                    tracing::warn!("Lost connection to redis ...");
                }
            }
        })
    }
}

impl<V> ::std::borrow::Borrow<V> for StoredValue<V> {
    fn borrow(&self) -> &V {
        &self.value
    }
}
