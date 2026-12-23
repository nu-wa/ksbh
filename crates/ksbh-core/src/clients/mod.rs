//! Per-client counters. KSBH records what clients do and modules decide what it means: nothing
//! here judges a client.
//!
//! Every request is counted against up to three keys: the session (only once the client has sent
//! back a valid cookie), its address (IPv4 /32, IPv6 /64) and its network (IPv4 /24, IPv6 /48).

mod entry;
pub mod ja4;
mod keys;
mod signals;
#[cfg(test)]
mod tests;

use ::std::{
    sync::{Mutex, MutexGuard, PoisonError},
    time::Instant,
};

use entry::Entry;

pub use entry::{ClientInfo, Counts, Response};
pub use keys::{ClientKeys, KeyPrefixes};
pub use signals::Signals;

/// With `SLOTS_PER_BUCKET`, the most keys tracked at once: about 130k. Keys are keyed hashes, so a
/// client cannot choose which bucket it lands in.
const BUCKETS: usize = 16_384;
const SLOTS_PER_BUCKET: usize = 8;

pub type Key = [u8; 16];

/// `keys[i]` owns `entries[i]`. The keys are stored apart from the much larger entries, so a
/// lookup reads two cache lines.
#[derive(Default)]
struct Bucket {
    keys: Vec<Key>,
    entries: Vec<Entry>,
}

pub struct Clients {
    pub signals: Signals,
    buckets: Box<[Mutex<Bucket>]>,
}

impl Bucket {
    fn entry(&mut self, key: &Key) -> Option<&mut Entry> {
        let position = self.keys.iter().position(|known| known == key)?;
        self.entries.get_mut(position)
    }
}

impl Clients {
    pub fn new() -> Self {
        Self {
            signals: Signals::default(),
            buckets: (0..BUCKETS)
                .map(|_| Mutex::new(Bucket::default()))
                .collect(),
        }
    }

    fn bucket(&self, key: &Key) -> MutexGuard<'_, Bucket> {
        let index = usize::from(u16::from_le_bytes([key[0], key[1]])) % BUCKETS;
        // Counters stay usable if a holder panicked: every value in them is valid on its own.
        #[expect(clippy::indexing_slicing, reason = "index is reduced modulo BUCKETS")]
        self.buckets[index]
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// Counts an incoming request against each of its keys. Runs before modules do, so a module
    /// sees the request it is deciding on.
    pub fn request_started(&self, keys: &ClientKeys, now: Instant) {
        for key in keys.iter() {
            let mut bucket = self.bucket(key);
            let position = match bucket.keys.iter().position(|known| known == key) {
                Some(position) => position,
                None if bucket.keys.len() < SLOTS_PER_BUCKET => {
                    bucket.keys.push(*key);
                    bucket.entries.push(Entry::new(now));
                    bucket.keys.len() - 1
                }
                None => {
                    let oldest = bucket
                        .entries
                        .iter()
                        .enumerate()
                        .min_by_key(|(_, entry)| entry.last_seen)
                        .map_or(0, |(position, _)| position);
                    if let Some(known) = bucket.keys.get_mut(oldest) {
                        *known = *key;
                    }
                    if let Some(entry) = bucket.entries.get_mut(oldest) {
                        *entry = Entry::new(now);
                    }
                    oldest
                }
            };
            #[expect(
                clippy::indexing_slicing,
                reason = "position was found in or written to this bucket above"
            )]
            bucket.entries[position].request_started(&keys.source, now);
        }
    }

    /// Counts how a request ended. A key that was evicted in the meantime is not recreated.
    pub fn request_finished(
        &self,
        keys: &ClientKeys,
        response: Response,
        path: &str,
        now: Instant,
    ) {
        for key in keys.iter() {
            let mut bucket = self.bucket(key);
            if let Some(entry) = bucket.entry(key) {
                entry.request_finished(response, path, now);
            }
        }
    }

    pub fn get(&self, key: &Key, now: Instant) -> Option<ClientInfo> {
        Some(self.bucket(key).entry(key)?.info(now))
    }

    pub fn add_signal(&self, key: &Key, name: &str, amount: f64, now: Instant) {
        let mut bucket = self.bucket(key);
        if let Some(entry) = bucket.entry(key) {
            entry.add_signal(name, amount, now);
        }
    }

    pub fn signal(&self, key: &Key, name: &str, now: Instant) -> f64 {
        self.bucket(key)
            .entry(key)
            .map_or(0.0, |entry| entry.signal(name, now))
    }
}

impl Default for Clients {
    fn default() -> Self {
        Self::new()
    }
}
