use ::std::sync::Arc;

use dashmap::DashMap;

use crate::clients::ClientKeys;

/// How many requests one client address may have open with an unfinished body and no response yet.
/// Each of them holds a connection to a backend for as long as the client likes.
const MAX_PER_ADDRESS: u32 = 256;

#[derive(Default, Clone)]
pub(crate) struct OpenBodies {
    counts: Arc<DashMap<[u8; 16], u32>>,
}

/// One open request. Dropping it gives the slot back.
pub(crate) struct OpenBody {
    counts: Arc<DashMap<[u8; 16], u32>>,
    address: [u8; 16],
}

impl OpenBodies {
    /// `None` when this client already has as many open bodies as it may.
    pub(crate) fn open(&self, client: &ClientKeys) -> Option<OpenBody> {
        // IPv6 clients usually own a whole /64, so that is what is counted.
        let address = match client.ip {
            ::std::net::IpAddr::V4(ip) => ip.to_ipv6_mapped().octets(),
            ::std::net::IpAddr::V6(ip) => (u128::from(ip) & !u128::from(u64::MAX)).to_be_bytes(),
        };

        let mut count = self.counts.entry(address).or_insert(0);
        if *count >= MAX_PER_ADDRESS {
            return None;
        }
        *count += 1;

        Some(OpenBody {
            counts: Arc::clone(&self.counts),
            address,
        })
    }
}

impl Drop for OpenBody {
    fn drop(&mut self) {
        if let ::dashmap::mapref::entry::Entry::Occupied(mut entry) =
            self.counts.entry(self.address)
        {
            *entry.get_mut() -= 1;
            if *entry.get() == 0 {
                entry.remove();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn client(address: &str) -> Option<ClientKeys> {
        let address = address.parse().ok()?;
        Some(ClientKeys::new(address, &Default::default(), &[0; 32]))
    }

    #[test]
    fn caps_one_address_and_gives_slots_back() {
        let bodies = OpenBodies::default();
        let Some(one) = client("203.0.113.1") else {
            return;
        };
        let mut open: Vec<_> = (0..MAX_PER_ADDRESS)
            .filter_map(|_| bodies.open(&one))
            .collect();
        assert_eq!(open.len(), 256);
        assert!(bodies.open(&one).is_none());
        assert!(client("203.0.113.2").is_some_and(|other| bodies.open(&other).is_some()));
        open.pop();
        assert!(bodies.open(&one).is_some());
        drop(open);
        assert!(bodies.counts.is_empty());
    }

    #[test]
    fn an_ipv6_network_of_64_bits_is_one_client() {
        let bodies = OpenBodies::default();
        let (Some(one), Some(same), Some(other)) = (
            client("2001:db8:1:2::1"),
            client("2001:db8:1:2:ffff::9"),
            client("2001:db8:1:3::1"),
        ) else {
            return;
        };
        let _open: Vec<_> = (0..MAX_PER_ADDRESS)
            .filter_map(|_| bodies.open(&one))
            .collect();
        assert!(bodies.open(&same).is_none());
        assert!(bodies.open(&other).is_some());
    }
}
