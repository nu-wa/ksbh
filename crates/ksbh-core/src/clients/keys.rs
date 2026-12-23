use ::std::net::IpAddr;

use super::Key;

/// How many leading bits of an address make up each key.
#[derive(Debug, Clone, Copy, serde::Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct KeyPrefixes {
    pub ipv4_address: u8,
    pub ipv4_network: u8,
    pub ipv6_address: u8,
    pub ipv6_network: u8,
}

/// The keys one request is counted against.
#[derive(Debug, Clone, Copy)]
pub struct ClientKeys {
    pub address: Key,
    pub network: Key,
    /// Set only when the request carried a valid session cookie.
    pub session: Option<Key>,
    pub ip: IpAddr,
    /// Set when `proxy.ja4` is on and the client's TLS connection was fingerprinted.
    pub ja4: Option<super::ja4::Ja4>,
    /// Hash of the full address, for estimating how many addresses a key is used from.
    pub(super) source: Key,
}

impl Default for KeyPrefixes {
    fn default() -> Self {
        Self {
            ipv4_address: 32,
            ipv4_network: 24,
            ipv6_address: 64,
            ipv6_network: 48,
        }
    }
}

impl ClientKeys {
    pub fn new(address: IpAddr, prefixes: &KeyPrefixes, secret: &[u8; 32]) -> Self {
        let address = address.to_canonical();
        let (bits, address_prefix, network_prefix) = match address {
            IpAddr::V4(v4) => (
                u128::from(v4.to_bits()) << 96,
                prefixes.ipv4_address,
                prefixes.ipv4_network,
            ),
            IpAddr::V6(v6) => (v6.to_bits(), prefixes.ipv6_address, prefixes.ipv6_network),
        };
        let hash = |kind: u8, prefix: u8| {
            let mask = u128::MAX
                .checked_shl(128 - u32::from(prefix.min(128)))
                .unwrap_or(0);
            let mut input = [0u8; 19];
            input[0] = kind;
            input[1] = u8::from(address.is_ipv6());
            input[2] = prefix;
            input[3..].copy_from_slice(&(bits & mask).to_be_bytes());
            let mut key = Key::default();
            key.copy_from_slice(&blake3::keyed_hash(secret, &input).as_bytes()[..16]);
            key
        };

        Self {
            address: hash(1, address_prefix),
            network: hash(2, network_prefix),
            session: None,
            ip: address,
            ja4: None,
            source: hash(3, 128),
        }
    }

    pub fn set_session(&mut self, session_id: uuid::Uuid, secret: &[u8; 32]) {
        let mut key = Key::default();
        key.copy_from_slice(&blake3::keyed_hash(secret, session_id.as_bytes()).as_bytes()[..16]);
        self.session = Some(key);
    }

    pub(super) fn iter(&self) -> impl Iterator<Item = &Key> {
        [
            Some(&self.address),
            Some(&self.network),
            self.session.as_ref(),
        ]
        .into_iter()
        .flatten()
    }
}
