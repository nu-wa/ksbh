use ::std::{
    hash::{DefaultHasher, Hash, Hasher},
    time::{Duration, Instant},
};

use super::Key;

const RECENT_HALF_LIFE: Duration = Duration::from_secs(10);
const HISTORY_HALF_LIFE: Duration = Duration::from_secs(600);

/// Missing paths remembered per key, so asking for the same missing file again is not counted as
/// another missing path.
const REMEMBERED_PATHS: usize = 16;
/// Bits used to estimate how many addresses a key is used from. Good to a few thousand.
const ADDRESS_BITS: usize = 512;
const MAX_SIGNALS: usize = 8;
const MAX_SIGNAL_NAME: usize = 64;

/// How a request ended, as far as the counters care.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Response {
    Success,
    ClientError,
    Missing,
    ServerError,
    /// A module answered with an error status. Kept apart from client errors, so being blocked is
    /// not itself evidence against the client.
    Blocked,
}

/// Exponentially decayed event counts.
#[derive(Debug, Clone, Copy, Default)]
pub struct Counts {
    pub requests: f64,
    pub success: f64,
    pub client_errors: f64,
    pub missing_paths: f64,
    pub server_errors: f64,
    pub blocked: f64,
}

#[derive(Debug, Clone)]
pub struct ClientInfo {
    /// Counts with a 10 second half-life.
    pub recent: Counts,
    /// Counts with a 10 minute half-life.
    pub history: Counts,
    pub age: Duration,
    pub distinct_addresses: f64,
}

pub(super) struct Entry {
    pub(super) last_seen: Instant,
    first_seen: Instant,
    recent: Counts,
    history: Counts,
    /// Allocated on the first missing path. Most clients never ask for one.
    paths: Option<Box<[u64; REMEMBERED_PATHS]>>,
    next_path: usize,
    addresses: [u64; ADDRESS_BITS / 64],
    /// Module-defined counters, with the history half-life. Valued as of `last_seen`.
    signals: Vec<(Box<str>, f64)>,
}

impl Counts {
    fn scaled(&self, factor: f64) -> Self {
        Self {
            requests: self.requests * factor,
            success: self.success * factor,
            client_errors: self.client_errors * factor,
            missing_paths: self.missing_paths * factor,
            server_errors: self.server_errors * factor,
            blocked: self.blocked * factor,
        }
    }
}

fn decay(elapsed: Duration, half_life: Duration) -> f64 {
    (-elapsed.as_secs_f64() / half_life.as_secs_f64()).exp2()
}

impl Entry {
    pub(super) fn new(now: Instant) -> Self {
        Self {
            last_seen: now,
            first_seen: now,
            recent: Counts::default(),
            history: Counts::default(),
            paths: None,
            next_path: 0,
            addresses: [0; ADDRESS_BITS / 64],
            signals: Vec::new(),
        }
    }

    /// Brings every counter forward to `now`, so new events can be added to it.
    fn advance(&mut self, now: Instant) {
        let elapsed = now.saturating_duration_since(self.last_seen);
        if elapsed.is_zero() {
            return;
        }
        let factor = decay(elapsed, HISTORY_HALF_LIFE);
        self.recent = self.recent.scaled(decay(elapsed, RECENT_HALF_LIFE));
        self.history = self.history.scaled(factor);
        for (_, value) in &mut self.signals {
            *value *= factor;
        }
        self.last_seen = now;
    }

    #[expect(
        clippy::indexing_slicing,
        reason = "bit is reduced modulo ADDRESS_BITS"
    )]
    pub(super) fn request_started(&mut self, source: &Key, now: Instant) {
        self.advance(now);
        self.recent.requests += 1.0;
        self.history.requests += 1.0;
        let bit = usize::from(u16::from_le_bytes([source[0], source[1]])) % ADDRESS_BITS;
        self.addresses[bit / 64] |= 1 << (bit % 64);
    }

    #[expect(
        clippy::indexing_slicing,
        reason = "next_path is kept modulo REMEMBERED_PATHS"
    )]
    pub(super) fn request_finished(&mut self, response: super::Response, path: &str, now: Instant) {
        self.advance(now);

        let mut new_missing_path = false;
        if response == Response::Missing {
            let mut hasher = DefaultHasher::new();
            path.hash(&mut hasher);
            // Zero marks an empty slot.
            let hash = hasher.finish().max(1);
            let paths = self
                .paths
                .get_or_insert_with(|| Box::new([0; REMEMBERED_PATHS]));
            if !paths.contains(&hash) {
                paths[self.next_path] = hash;
                self.next_path = (self.next_path + 1) % REMEMBERED_PATHS;
                new_missing_path = true;
            }
        }

        for counts in [&mut self.recent, &mut self.history] {
            match response {
                Response::Success => counts.success += 1.0,
                Response::ClientError | Response::Missing => counts.client_errors += 1.0,
                Response::ServerError => counts.server_errors += 1.0,
                Response::Blocked => counts.blocked += 1.0,
            }
            if new_missing_path {
                counts.missing_paths += 1.0;
            }
        }
    }

    pub(super) fn info(&self, now: Instant) -> ClientInfo {
        let elapsed = now.saturating_duration_since(self.last_seen);
        let bits = ADDRESS_BITS as f64;
        let set: u32 = self.addresses.iter().map(|word| word.count_ones()).sum();
        let unset = (bits - f64::from(set)).max(1.0);

        ClientInfo {
            recent: self.recent.scaled(decay(elapsed, RECENT_HALF_LIFE)),
            history: self.history.scaled(decay(elapsed, HISTORY_HALF_LIFE)),
            age: now.saturating_duration_since(self.first_seen),
            // Linear counting: corrects for addresses that hashed to the same bit.
            distinct_addresses: (bits * (bits / unset).ln()).round(),
        }
    }

    pub(super) fn add_signal(&mut self, name: &str, amount: f64, now: Instant) {
        if !amount.is_finite() || name.len() > MAX_SIGNAL_NAME {
            return;
        }
        self.advance(now);
        if let Some((_, value)) = self.signals.iter_mut().find(|(known, _)| **known == *name) {
            *value += amount;
        } else if self.signals.len() < MAX_SIGNALS {
            self.signals.push((name.into(), amount));
        }
    }

    pub(super) fn signal(&self, name: &str, now: Instant) -> f64 {
        let elapsed = now.saturating_duration_since(self.last_seen);
        self.signals
            .iter()
            .find(|(known, _)| **known == *name)
            .map_or(0.0, |(_, value)| value * decay(elapsed, HISTORY_HALF_LIFE))
    }
}
