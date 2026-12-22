#![expect(
    clippy::panic_in_result_fn,
    reason = "tests return Result for setup and assert on behavior"
)]

use ::std::{
    net::IpAddr,
    time::{Duration, Instant},
};

use super::{ClientKeys, Clients, KeyPrefixes, Response};

type TestResult = Result<(), Box<dyn ::std::error::Error>>;

const PREFIXES: KeyPrefixes = KeyPrefixes {
    ipv4_address: 32,
    ipv4_network: 24,
    ipv6_address: 64,
    ipv6_network: 48,
};
const SECRET: [u8; 32] = [7; 32];

fn keys(address: &str) -> Result<ClientKeys, ::std::net::AddrParseError> {
    Ok(ClientKeys::new(
        address.parse::<IpAddr>()?,
        &PREFIXES,
        &SECRET,
    ))
}

#[test]
fn rotating_inside_a_64_is_one_address() -> TestResult {
    let a = keys("2001:db8:1:2::1")?;
    let b = keys("2001:db8:1:2:dead:beef:0:9")?;
    assert_eq!(a.address, b.address);
    assert_ne!(a.address, keys("2001:db8:1:3::1")?.address);
    Ok(())
}

#[test]
fn rotating_inside_a_48_is_one_network() -> TestResult {
    let a = keys("2001:db8:1:2::1")?;
    assert_eq!(a.network, keys("2001:db8:1:ffff::1")?.network);
    assert_ne!(a.network, keys("2001:db8:2:2::1")?.network);
    Ok(())
}

#[test]
fn ipv4_is_keyed_by_address_and_24() -> TestResult {
    let a = keys("192.0.2.1")?;
    let b = keys("192.0.2.200")?;
    assert_ne!(a.address, b.address);
    assert_eq!(a.network, b.network);
    Ok(())
}

#[test]
fn a_mapped_ipv4_address_is_the_ipv4_client() -> TestResult {
    assert_eq!(
        keys("::ffff:192.0.2.1")?.address,
        keys("192.0.2.1")?.address
    );
    Ok(())
}

#[test]
fn counts_halve_after_their_half_life() -> TestResult {
    let clients = Clients::new();
    let keys = keys("192.0.2.1")?;
    let start = Instant::now();
    for _ in 0..100 {
        clients.request_started(&keys, start);
    }
    let later = clients
        .get(&keys.address, start + Duration::from_secs(10))
        .ok_or("no entry")?;
    assert!((later.recent.requests - 50.0).abs() < 0.01);
    assert!(later.history.requests > 98.0);
    Ok(())
}

#[test]
fn the_same_missing_path_counts_once() -> TestResult {
    let clients = Clients::new();
    let keys = keys("192.0.2.1")?;
    let now = Instant::now();
    clients.request_started(&keys, now);
    for _ in 0..50 {
        clients.request_finished(&keys, Response::Missing, "/favicon.ico", now);
    }
    clients.request_finished(&keys, Response::Missing, "/.env", now);
    let info = clients.get(&keys.address, now).ok_or("no entry")?;
    assert_eq!(info.history.missing_paths, 2.0);
    assert_eq!(info.history.client_errors, 51.0);
    Ok(())
}

#[test]
fn being_blocked_is_not_a_client_error() -> TestResult {
    let clients = Clients::new();
    let keys = keys("192.0.2.1")?;
    let now = Instant::now();
    clients.request_started(&keys, now);
    clients.request_finished(&keys, Response::Blocked, "/", now);
    let info = clients.get(&keys.address, now).ok_or("no entry")?;
    assert_eq!(info.recent.blocked, 1.0);
    assert_eq!(info.recent.client_errors, 0.0);
    Ok(())
}

#[test]
fn a_session_sees_how_many_addresses_use_it() -> TestResult {
    let clients = Clients::new();
    let now = Instant::now();
    let session = uuid::Uuid::from_u128(1);
    let mut last = keys("192.0.2.1")?;
    for n in 0..1000u32 {
        last = ClientKeys::new(
            IpAddr::from((n + 0x0a00_0000).to_be_bytes()),
            &PREFIXES,
            &SECRET,
        );
        last.set_session(session, &SECRET);
        clients.request_started(&last, now);
    }
    let key = last.session.ok_or("no session key")?;
    let seen = clients.get(&key, now).ok_or("no entry")?.distinct_addresses;
    assert!((800.0..1200.0).contains(&seen), "estimated {seen}");
    Ok(())
}

#[test]
fn a_request_without_a_valid_cookie_creates_no_session_entry() -> TestResult {
    assert!(keys("192.0.2.1")?.session.is_none());
    Ok(())
}

#[test]
fn a_full_bucket_evicts_the_least_recently_seen() {
    let clients = Clients::new();
    let start = Instant::now();
    let key_of = |n: u8| {
        let mut key = [0u8; 16];
        key[15] = n;
        key
    };
    for n in 0..9u8 {
        let keys = ClientKeys {
            address: key_of(n),
            network: key_of(n),
            session: None,
            ip: IpAddr::from([0, 0, 0, n]),
            ja4: None,
            source: key_of(n),
        };
        clients.request_started(&keys, start + Duration::from_secs(u64::from(n)));
    }
    assert!(clients.get(&key_of(0), start).is_none());
    assert!(clients.get(&key_of(8), start).is_some());
}

#[test]
fn signals_add_up_and_fade() -> TestResult {
    let clients = Clients::new();
    let keys = keys("192.0.2.1")?;
    let now = Instant::now();
    clients.request_started(&keys, now);
    clients.add_signal(&keys.address, "login-failed", 4.0, now);
    clients.add_signal(&keys.address, "login-failed", 4.0, now);
    let value = clients.signal(
        &keys.address,
        "login-failed",
        now + Duration::from_secs(600),
    );
    assert!((value - 4.0).abs() < 0.01);
    Ok(())
}
