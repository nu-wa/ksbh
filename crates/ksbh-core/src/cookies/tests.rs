#![expect(
    clippy::panic_in_result_fn,
    reason = "tests return Result for setup and assert on behavior"
)]

use super::*;

fn cookie_expiring_at(expires_at: i64) -> ProxyCookie {
    ProxyCookie {
        session_id: uuid::Uuid::nil(),
        expires_at,
    }
}

const TTL: ::std::time::Duration = ::std::time::Duration::from_secs(1000);
const HOST: &str = "app.test";

#[test]
fn a_fresh_cookie_is_not_renewed() {
    assert!(!cookie_expiring_at(1_000_000 + 1000).needs_renewal(TTL, 1_000_000));
    assert!(!cookie_expiring_at(1_000_000 + 500).needs_renewal(TTL, 1_000_000));
}

#[test]
fn a_cookie_under_half_its_ttl_is_renewed() {
    assert!(cookie_expiring_at(1_000_000 + 499).needs_renewal(TTL, 1_000_000));
    assert!(cookie_expiring_at(1_000_000).needs_renewal(TTL, 1_000_000));
    assert!(cookie_expiring_at(999_000).needs_renewal(TTL, 1_000_000));
}

fn settings(name: &str) -> CookieConfig {
    let key = cookie::Key::generate();
    CookieConfig {
        name: name.to_string(),
        secure: true,
        same_site: Default::default(),
        cipher: <aes_gcm::Aes256Gcm as aes_gcm::KeyInit>::new(key.encryption().into()),
        key,
        ttl: TTL,
    }
}

/// The value part of a cookie sealed by the `cookie` crate itself. The jar uses the cookie
/// name as associated data, so it is given the name and host KSBH seals against.
fn sealed(settings: &CookieConfig, plaintext: &str) -> String {
    let name = format!("{}\0{HOST}", settings.name);
    let mut jar = cookie::CookieJar::new();
    jar.private_mut(&settings.key)
        .add(cookie::Cookie::new(name.clone(), plaintext.to_string()));
    jar.get(&name)
        .map(|cookie| cookie.value().to_string())
        .unwrap_or_default()
}

#[test]
fn opens_a_cookie_sealed_by_the_cookie_crate() -> Result<(), ProxyCookieError> {
    let settings = settings("ksbh");
    for _ in 0..500 {
        let session_id = uuid::Uuid::new_v4();
        let value = sealed(&settings, &format!("{session_id}:{}", i64::MAX));
        let cookie = ProxyCookie::decrypt(&value, &settings, HOST)?;
        assert_eq!(cookie.session_id, session_id);
        assert_eq!(cookie.expires_at, i64::MAX);
    }
    Ok(())
}

#[test]
fn opens_what_to_cookie_header_writes() -> Result<(), ProxyCookieError> {
    let settings = settings("ksbh");
    let issued = ProxyCookie::new(uuid::Uuid::new_v4(), &settings)?;
    let header = issued.to_cookie_header(&settings, HOST)?;
    let parsed = cookie::Cookie::split_parse(header.as_str())
        .flatten()
        .find(|cookie| cookie.name() == "ksbh")
        .ok_or(ProxyCookieError::NoCookie)?;
    let opened = ProxyCookie::decrypt(parsed.value(), &settings, HOST)?;
    assert_eq!(opened.session_id, issued.session_id);
    assert_eq!(opened.expires_at, issued.expires_at);
    Ok(())
}

#[test]
fn the_cookie_crate_opens_what_to_cookie_header_writes() -> Result<(), ProxyCookieError> {
    let settings = settings("ksbh");
    let issued = ProxyCookie::new(uuid::Uuid::new_v4(), &settings)?;
    let header = issued.to_cookie_header(&settings, HOST)?;
    let mut written = cookie::Cookie::parse(header)
        .map_err(|error| ProxyCookieError::CookieError(error.to_string()))?;
    let name = format!("ksbh\0{HOST}");
    written.set_name(name.clone());
    let mut jar = cookie::CookieJar::new();
    jar.add_original(written);
    let opened = jar
        .private(&settings.key)
        .get(&name)
        .ok_or(ProxyCookieError::NoCookie)?;
    assert_eq!(
        opened.value(),
        format!("{}:{}", issued.session_id, issued.expires_at)
    );
    Ok(())
}

#[test]
fn rejects_a_change_to_any_character() {
    let settings = settings("ksbh");
    let value = sealed(&settings, &format!("{}:{}", uuid::Uuid::new_v4(), i64::MAX));
    for position in 0..value.len() {
        let mut tampered = value.clone().into_bytes();
        tampered[position] = if tampered[position] == b'A' {
            b'B'
        } else {
            b'A'
        };
        let tampered = String::from_utf8_lossy(&tampered);
        assert!(
            ProxyCookie::decrypt(&tampered, &settings, HOST).is_err(),
            "accepted a change at {position}"
        );
    }
}

#[test]
fn rejects_another_key_and_another_cookie_name() {
    let ours = settings("ksbh");
    let value = sealed(&ours, &format!("{}:{}", uuid::Uuid::new_v4(), i64::MAX));
    ProxyCookie::decrypt(&value, &settings("ksbh"), HOST).unwrap_err();

    let renamed = CookieConfig {
        name: "other".to_string(),
        ..ours
    };
    ProxyCookie::decrypt(&value, &renamed, HOST).unwrap_err();
}

#[test]
fn rejects_a_cookie_issued_on_another_host() {
    let settings = settings("ksbh");
    let value = sealed(&settings, &format!("{}:{}", uuid::Uuid::new_v4(), i64::MAX));
    for host in ["other.test", "app.test.evil.test", "sub.app.test", ""] {
        ProxyCookie::decrypt(&value, &settings, host).unwrap_err();
    }
}

#[test]
fn rejects_values_of_the_wrong_shape() {
    let settings = settings("ksbh");
    let oversized = "A".repeat(4096);
    for value in ["", "A", "AAAA", "not base64!", oversized.as_str()] {
        ProxyCookie::decrypt(value, &settings, HOST).unwrap_err();
    }
    for plaintext in ["", "no-colon", "not-a-uuid:99999999999", ":"] {
        ProxyCookie::decrypt(&sealed(&settings, plaintext), &settings, HOST).unwrap_err();
    }
}

#[test]
fn rejects_an_expired_cookie() {
    let settings = settings("ksbh");
    let value = sealed(&settings, &format!("{}:1", uuid::Uuid::new_v4()));
    assert!(matches!(
        ProxyCookie::decrypt(&value, &settings, HOST),
        Err(ProxyCookieError::ExpiredCookie)
    ));
}
