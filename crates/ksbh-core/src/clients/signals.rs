//! Optional facts about a client that do not come from counting its requests. Both are off unless
//! configured.

use ::std::{
    net::{IpAddr, SocketAddr},
    path::Path,
    sync::{Mutex, PoisonError},
};

use super::ja4::Ja4;

/// Fingerprints of open connections, by peer address. Two connections that hash to the same slot
/// cost the older one its fingerprint, which modules see as "no fingerprint".
const JA4_SLOTS: usize = 65_536;

type Slots = Box<[Mutex<Option<(SocketAddr, Ja4)>>]>;

#[derive(Default)]
pub struct Signals {
    ja4: Option<Slots>,
    asn: Option<maxminddb::Reader<Vec<u8>>>,
}

impl Signals {
    pub fn new(ja4: bool, asn_database: Option<&Path>) -> Result<Self, maxminddb::MaxMindDbError> {
        Ok(Self {
            ja4: ja4.then(|| (0..JA4_SLOTS).map(|_| Mutex::new(None)).collect()),
            asn: asn_database
                .map(maxminddb::Reader::open_readfile)
                .transpose()?,
        })
    }

    /// Records the fingerprint of a new connection, or with `None` clears what an earlier
    /// connection from the same address and port left behind.
    pub fn set_ja4(&self, peer: SocketAddr, fingerprint: Option<Ja4>) {
        let Some(slots) = &self.ja4 else {
            return;
        };
        #[expect(
            clippy::indexing_slicing,
            reason = "slot_of is reduced modulo the slot count"
        )]
        let mut slot = slots[slot_of(peer)]
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        *slot = fingerprint.map(|fingerprint| (peer, fingerprint));
    }

    pub fn ja4(&self, peer: SocketAddr) -> Option<Ja4> {
        #[expect(
            clippy::indexing_slicing,
            reason = "slot_of is reduced modulo the slot count"
        )]
        let slot = self.ja4.as_ref()?[slot_of(peer)]
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        slot.filter(|(owner, _)| *owner == peer)
            .map(|(_, fingerprint)| fingerprint)
    }

    /// The autonomous system number and organization that announce `address`.
    pub fn asn(&self, address: IpAddr) -> Option<(u32, String)> {
        let record = self.asn.as_ref()?.lookup(address).ok()?;
        let asn = record.decode::<maxminddb::geoip2::Asn>().ok()??;
        let organization = asn.autonomous_system_organization.unwrap_or_default();
        Some((asn.autonomous_system_number?, organization.to_string()))
    }
}

fn slot_of(peer: SocketAddr) -> usize {
    use ::std::hash::{BuildHasher, BuildHasherDefault, DefaultHasher};

    let hash = BuildHasherDefault::<DefaultHasher>::default().hash_one(peer);
    hash as usize % JA4_SLOTS
}
