use ::std::{collections::HashMap, net::IpAddr};

use ipnet::IpNet;

/// The networks of each prefix length, longest first.
fn longest_first<K>(sets: HashMap<u8, HashMap<K, String>>) -> Vec<(u8, HashMap<K, String>)> {
    let mut sets: Vec<_> = sets.into_iter().collect();
    sets.sort_by_key(|(length, _networks)| ::std::cmp::Reverse(*length));
    sets
}

/// Networks with a label each, from a file of `network [label]` lines.
pub struct CidrSet {
    /// Prefix length and the networks of that length, longest prefix first.
    v4: Vec<(u8, HashMap<u32, String>)>,
    v6: Vec<(u8, HashMap<u128, String>)>,
}

impl CidrSet {
    /// `None` when a line is not a network. A line without a length is a single host, and the
    /// first of two lines for the same network wins.
    pub fn parse(text: &str) -> Option<Self> {
        let mut v4: HashMap<u8, HashMap<u32, String>> = HashMap::new();
        let mut v6: HashMap<u8, HashMap<u128, String>> = HashMap::new();

        for line in text.lines().map(str::trim) {
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let (network, label) = line.split_once(char::is_whitespace).unwrap_or((line, ""));
            let network = match network.contains('/') {
                true => network.parse::<IpNet>().ok()?,
                false => IpNet::from(network.parse::<IpAddr>().ok()?),
            };
            let label = label.trim().to_string();
            // Clients are matched as IPv4 when they are IPv4-mapped, so entries are too.
            let network = match network {
                IpNet::V6(mapped) if mapped.prefix_len() >= 96 => mapped
                    .addr()
                    .to_ipv4_mapped()
                    .and_then(|v4| ipnet::Ipv4Net::new(v4, mapped.prefix_len() - 96).ok())
                    .map_or(network, IpNet::V4),
                other => other,
            };
            match network.trunc() {
                IpNet::V4(network) => {
                    v4.entry(network.prefix_len())
                        .or_default()
                        .entry(u32::from(network.network()))
                        .or_insert(label);
                }
                IpNet::V6(network) => {
                    v6.entry(network.prefix_len())
                        .or_default()
                        .entry(u128::from(network.network()))
                        .or_insert(label);
                }
            }
        }

        Some(Self {
            v4: longest_first(v4),
            v6: longest_first(v6),
        })
    }

    /// The label of the longest network that holds `address`.
    pub fn find(&self, address: IpAddr) -> Option<&str> {
        match address.to_canonical() {
            IpAddr::V4(address) => {
                let address = u32::from(address);
                self.v4.iter().find_map(|(length, networks)| {
                    let key = address & u32::MAX.checked_shl(32 - u32::from(*length)).unwrap_or(0);
                    networks.get(&key).map(String::as_str)
                })
            }
            IpAddr::V6(address) => {
                let address = u128::from(address);
                self.v6.iter().find_map(|(length, networks)| {
                    let key =
                        address & u128::MAX.checked_shl(128 - u32::from(*length)).unwrap_or(0);
                    networks.get(&key).map(String::as_str)
                })
            }
        }
    }
}
