//! A hot in-memory cache in front of Postgres. Writes land in memory, and `save_new_entries` copies
//! them to Postgres shortly after, off the request path. An entry leaves memory after the hot TTL.
//! Memory holds at most `memory_max_entries` entries and `memory_max_bytes` bytes of values, with or
//! without Postgres.

mod cold;
mod hot;
mod persist;

use ::std::{
    cmp::Eq,
    fmt::Debug,
    hash::{Hash, Hasher},
    sync::{
        Arc,
        atomic::{AtomicU64, AtomicUsize, Ordering},
    },
};

use dashmap::{DashMap, DashSet};
use tokio::{
    sync::Mutex,
    time::{Duration, Instant},
};

use super::Storage;

/// Number of independent key locks. Keys hash onto these, so unrelated keys rarely wait on each other.
const KEY_LOCK_STRIPES: usize = 64;

/// How many bytes a stored value holds in memory, for `memory_max_bytes`.
pub trait ByteSize {
    fn byte_size(&self) -> usize;
}

impl ByteSize for Vec<u8> {
    fn byte_size(&self) -> usize {
        self.len()
    }
}

pub trait EncodeKey {
    fn encode(&self) -> Result<Vec<u8>, StorageMapError>;
}

#[derive(Debug, thiserror::Error)]
pub enum StorageMapError {
    #[error("invalid ttl supplied")]
    InvalidTTL,
    #[error("storage key is too large to encode")]
    KeyTooLarge,
    #[error(transparent)]
    Storage(#[from] crate::storage::StorageError),
    #[error("decoding error {0}")]
    DecodingError(#[from] rmp_serde::decode::Error),
}

/// Hot/cold cache with Postgres persistence.
///
/// - Hot cache: in-memory with TTL (default 1 hour)
/// - Cold cache: Postgres with separate TTL (default 24 hours)
#[derive(Clone)]
pub struct StorageMap<K: Eq + Hash, V> {
    hot_ttl: Duration,
    default_ttl: Duration,
    max_ttl: Duration,
    /// A value in memory that Postgres has is asked for again after this long, so what another
    /// instance deleted or changed stops being used.
    revalidate_after: Duration,
    /// Most entries held in memory.
    memory_max_entries: usize,
    /// Most bytes of values held in memory.
    memory_max_bytes: usize,
    /// Bytes held by every entry in `container`. Kept by `Charge`, not by hand.
    held_bytes: Arc<AtomicUsize>,
    container: Arc<DashMap<K, StoredValue<V>>>,
    storage: Storage,
    /// Serializes `take`, `delete` and the flush of one entry for keys that share a stripe. These
    /// operations can find the same key in memory and in Postgres, so two of them must not interleave.
    /// `get`, `set` and `update` never take it.
    key_locks: Arc<[Mutex<()>]>,
    /// Bumped by `take` and `delete` after they have removed the key from Postgres. A read that loaded
    /// the key from Postgres while that happened drops its copy, so a removed key is not brought back.
    removals: Arc<AtomicU64>,
    next_version: Arc<AtomicU64>,
    /// Keys whose delete Postgres did not confirm. What Postgres holds for them must not be read.
    failed_deletes: Arc<DashSet<K>>,
}

/// The bytes one entry adds to `held_bytes`. They come back when the entry is dropped, wherever
/// that happens: eviction, expiry, `take`, `delete` or a replaced value.
#[derive(Debug)]
struct Charge {
    bytes: usize,
    total: Arc<AtomicUsize>,
}

impl Charge {
    fn new(total: &Arc<AtomicUsize>, bytes: usize) -> Self {
        total.fetch_add(bytes, Ordering::Relaxed);
        Self {
            bytes,
            total: Arc::clone(total),
        }
    }
}

impl Drop for Charge {
    fn drop(&mut self) {
        self.total.fetch_sub(self.bytes, Ordering::Relaxed);
    }
}

/// A value stored in the hot cache with expiration time.
#[derive(Debug)]
struct StoredValue<V> {
    value: V,
    hot_expires_at: Instant,
    logical_expires_at: Instant,
    /// Last read or write, used to pick eviction victims in memory-only mode.
    last_access: Instant,
    /// Identifies this exact entry, so a reader can remove its own copy and nothing newer.
    version: u64,
    /// Whether Postgres has this version of the value.
    saved: bool,
    /// When Postgres was last asked about a saved value.
    checked_at: Instant,
    charge: Charge,
}

impl<K: Eq + Hash, V> Debug for StorageMap<K, V> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "ttl: {:?}, default_ttl: {:?}",
            self.hot_ttl, self.default_ttl
        )
    }
}

impl<K, V> StorageMap<K, V>
where
    K: Eq + Hash,
{
    /// Creates a new StorageMap.
    ///
    /// - `hot_ttl`: Hot cache TTL (defaults to 1 hour)
    /// - `default_ttl`: Cold cache TTL for Postgres persistence (defaults to 24 hours)
    /// - `max_ttl`: Upper bound on any entry's lifetime
    /// - `memory_max_entries`: Most entries held in memory
    /// - `memory_max_bytes`: Most bytes of values held in memory
    pub fn new(
        hot_ttl: Duration,
        default_ttl: Duration,
        max_ttl: Duration,
        memory_max_entries: usize,
        memory_max_bytes: usize,
        storage: Storage,
        revalidate_after: Duration,
    ) -> Self {
        Self {
            hot_ttl,
            default_ttl,
            max_ttl,
            memory_max_entries,
            memory_max_bytes,
            revalidate_after,
            held_bytes: Arc::new(AtomicUsize::new(0)),
            storage,
            container: Arc::new(DashMap::new()),
            key_locks: (0..KEY_LOCK_STRIPES).map(|_| Mutex::new(())).collect(),
            removals: Arc::new(AtomicU64::new(0)),
            next_version: Arc::new(AtomicU64::new(0)),
            failed_deletes: Arc::new(DashSet::new()),
        }
    }
}

impl<K, V> StorageMap<K, V>
where
    K: Eq + Hash,
{
    fn key_lock(&self, key: &K) -> &Mutex<()> {
        let mut hasher = ::std::collections::hash_map::DefaultHasher::new();
        key.hash(&mut hasher);
        #[expect(
            clippy::indexing_slicing,
            reason = "the index is reduced modulo the lock count"
        )]
        &self.key_locks[hasher.finish() as usize % self.key_locks.len()]
    }

    /// The server behind the map.
    pub fn backend(&self) -> &Storage {
        &self.storage
    }

    fn new_version(&self) -> u64 {
        self.next_version.fetch_add(1, Ordering::Relaxed)
    }
}
