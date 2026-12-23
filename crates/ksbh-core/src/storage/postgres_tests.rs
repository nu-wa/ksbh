#![expect(
    clippy::panic_in_result_fn,
    reason = "tests return Result for setup and assert on behavior"
)]

//! The hot cache in front of a real Postgres. Real time and short TTLs are used, because expiry is
//! judged by the database's clock, which a paused Tokio clock cannot move.

use tokio::time::Duration;

use super::{
    StorageKey,
    test_support::{
        HOT_TTL, LOGICAL_TTL, PostgresServer, SETTLE, TestResult, key, map_on, map_with,
        raw_connection, stored, stored_ttl,
    },
};

#[tokio::test]
async fn persisted_entry_is_loaded_back_from_postgres() -> TestResult {
    let postgres = PostgresServer::start().await?;
    let map = map_on(&postgres.url, HOT_TTL).await?;
    map.set(key(1), vec![5], None).await?;

    tokio::time::sleep(SETTLE).await;
    map.expire_hot_entries().await;

    assert_eq!(map.entry_count(), 0);
    let mut conn = raw_connection(&postgres.url).await?;
    assert!(stored(&mut conn, &key(1)).await?);
    assert_eq!(map.get(&key(1)).await, Some(vec![5]));
    Ok(())
}

#[tokio::test]
async fn postgres_expires_entries_when_logical_ttl_passes() -> TestResult {
    let postgres = PostgresServer::start().await?;
    let map = map_on(&postgres.url, HOT_TTL).await?;
    map.set(key(1), vec![5], Some(Duration::from_millis(500)))
        .await?;

    tokio::time::sleep(SETTLE).await;
    map.expire_hot_entries().await;

    let mut conn = raw_connection(&postgres.url).await?;
    assert!(stored_ttl(&mut conn, &key(1)).await? > 0);

    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(stored_ttl(&mut conn, &key(1)).await?, -2);
    assert_eq!(map.get(&key(1)).await, None);
    Ok(())
}

#[tokio::test]
async fn persisted_ttl_is_the_remaining_time_not_the_full_ttl() -> TestResult {
    let postgres = PostgresServer::start().await?;
    let map = map_on(&postgres.url, HOT_TTL).await?;
    map.set(key(1), vec![5], Some(Duration::from_secs(10)))
        .await?;

    tokio::time::sleep(SETTLE).await;
    map.expire_hot_entries().await;

    let mut conn = raw_connection(&postgres.url).await?;
    let ttl = stored_ttl(&mut conn, &key(1)).await?;
    assert!(ttl > 9_000, "ttl {ttl} lost too much time");
    assert!(ttl < 9_900, "ttl {ttl} was not reduced by the hot time");
    Ok(())
}

#[tokio::test]
async fn max_ttl_caps_the_stored_lifetime() -> TestResult {
    let postgres = PostgresServer::start().await?;
    let map = map_with(
        &postgres.url,
        HOT_TTL,
        Duration::from_secs(1),
        Duration::from_secs(5),
    )
    .await?;
    map.set(key(1), vec![5], Some(Duration::from_secs(10)))
        .await?;

    tokio::time::sleep(SETTLE).await;
    map.expire_hot_entries().await;

    let mut conn = raw_connection(&postgres.url).await?;
    let ttl = stored_ttl(&mut conn, &key(1)).await?;
    assert!(ttl > 0 && ttl <= 1_000, "ttl {ttl} exceeds max_ttl");
    Ok(())
}

#[tokio::test]
async fn persist_pass_leaves_entries_that_are_still_hot() -> TestResult {
    let postgres = PostgresServer::start().await?;
    let map = map_on(&postgres.url, HOT_TTL).await?;
    map.set(key(1), vec![1], None).await?;
    tokio::time::sleep(SETTLE).await;

    // Written after the first entry went cold, so the pass must not touch it.
    map.set(key(2), vec![2], None).await?;
    map.expire_hot_entries().await;

    assert_eq!(map.entry_count(), 1);
    let mut conn = raw_connection(&postgres.url).await?;
    assert!(stored(&mut conn, &key(1)).await?);
    assert!(!stored(&mut conn, &key(2)).await?);
    Ok(())
}

#[tokio::test]
async fn get_refreshes_the_hot_expiry() -> TestResult {
    let postgres = PostgresServer::start().await?;
    let hot = Duration::from_millis(200);
    let map = map_on(&postgres.url, hot).await?;
    map.set(key(1), vec![1], None).await?;

    tokio::time::sleep(Duration::from_millis(120)).await;
    assert_eq!(map.get(&key(1)).await, Some(vec![1]));
    tokio::time::sleep(Duration::from_millis(120)).await;

    // 240 ms after the write, but only 120 ms after the read that refreshed it.
    map.expire_hot_entries().await;
    assert_eq!(map.entry_count(), 1);
    let mut conn = raw_connection(&postgres.url).await?;
    assert!(!stored(&mut conn, &key(1)).await?);
    Ok(())
}

#[tokio::test]
async fn delete_removes_the_entry_from_memory_and_postgres() -> TestResult {
    let postgres = PostgresServer::start().await?;
    let map = map_on(&postgres.url, HOT_TTL).await?;
    map.set(key(1), vec![1], None).await?;
    tokio::time::sleep(SETTLE).await;
    map.expire_hot_entries().await;

    map.delete(&key(1)).await;

    assert_eq!(map.entry_count(), 0);
    let mut conn = raw_connection(&postgres.url).await?;
    assert!(!stored(&mut conn, &key(1)).await?);
    assert_eq!(map.get(&key(1)).await, None);
    Ok(())
}

#[tokio::test]
async fn take_returns_a_persisted_value_exactly_once() -> TestResult {
    let postgres = PostgresServer::start().await?;
    let map = map_on(&postgres.url, HOT_TTL).await?;
    map.set(key(1), vec![7], None).await?;
    tokio::time::sleep(SETTLE).await;
    map.expire_hot_entries().await;

    assert_eq!(map.take(&key(1)).await?, Some(vec![7]));
    assert_eq!(map.take(&key(1)).await?, None);

    let mut conn = raw_connection(&postgres.url).await?;
    assert!(!stored(&mut conn, &key(1)).await?);
    Ok(())
}

#[tokio::test]
async fn take_returns_an_unpersisted_hot_value_exactly_once() -> TestResult {
    let postgres = PostgresServer::start().await?;
    let map = map_on(&postgres.url, LOGICAL_TTL).await?;
    map.set(key(1), vec![8], None).await?;

    assert_eq!(map.take(&key(1)).await?, Some(vec![8]));
    assert_eq!(map.take(&key(1)).await?, None);
    Ok(())
}

#[tokio::test]
async fn take_of_an_expired_value_returns_none() -> TestResult {
    let postgres = PostgresServer::start().await?;
    let map = map_on(&postgres.url, HOT_TTL).await?;
    map.set(key(1), vec![9], Some(Duration::from_millis(300)))
        .await?;
    tokio::time::sleep(Duration::from_millis(400)).await;

    assert_eq!(map.take(&key(1)).await?, None);
    Ok(())
}

#[tokio::test]
async fn distinct_keys_do_not_collide_in_postgres() -> TestResult {
    let postgres = PostgresServer::start().await?;
    let writer = map_on(&postgres.url, HOT_TTL).await?;
    // The last two differ only in where the module name ends, so they test length-prefixing.
    let keys = [
        StorageKey::ModuleSession {
            module_name: "m".to_string(),
            session_id: uuid::Uuid::from_u128(1),
            key: "k".to_string(),
        },
        StorageKey::ModuleShared {
            module_name: "ab".to_string(),
            key: "c".to_string(),
        },
        StorageKey::ModuleShared {
            module_name: "a".to_string(),
            key: "bc".to_string(),
        },
        key(1),
    ];
    for (index, storage_key) in keys.iter().enumerate() {
        writer
            .set(storage_key.clone(), vec![index as u8], None)
            .await?;
    }
    tokio::time::sleep(SETTLE).await;
    writer.expire_hot_entries().await;

    let reader = map_on(&postgres.url, HOT_TTL).await?;
    for (index, storage_key) in keys.iter().enumerate() {
        assert_eq!(reader.get(storage_key).await, Some(vec![index as u8]));
    }
    Ok(())
}

#[tokio::test]
async fn the_memory_cap_applies_with_postgres_too() -> TestResult {
    let postgres = PostgresServer::start().await?;
    let storage = super::Storage::new(Some(&postgres.url), Duration::from_secs(5), 16).await?;
    let map = super::map::StorageMap::new(
        HOT_TTL,
        HOT_TTL,
        HOT_TTL,
        10,
        usize::MAX,
        storage,
        Duration::from_secs(3600),
    );
    for id in 0..10 {
        map.set(key(id), vec![id], None).await?;
    }
    map.save_new_entries().await;

    // Full. The entries Postgres has make room, and stay readable.
    map.set(key(10), vec![10], None).await?;
    assert!(map.entry_count() <= 10);
    assert_eq!(map.get_hot(&key(10)), Some(vec![10]));
    for id in 0..10 {
        assert_eq!(map.get(&key(id)).await, Some(vec![id]));
    }
    Ok(())
}

static LIVE_COPIES: ::std::sync::atomic::AtomicUsize = ::std::sync::atomic::AtomicUsize::new(0);
static MOST_COPIES: ::std::sync::atomic::AtomicUsize = ::std::sync::atomic::AtomicUsize::new(0);

/// A value that counts how many copies of it exist at once.
#[derive(serde::Serialize, serde::Deserialize)]
struct Counted {
    data: Vec<u8>,
    #[serde(skip)]
    copy: bool,
}

impl Clone for Counted {
    fn clone(&self) -> Self {
        use ::std::sync::atomic::Ordering::SeqCst;
        let live = LIVE_COPIES.fetch_add(1, SeqCst) + 1;
        MOST_COPIES.fetch_max(live, SeqCst);
        Self {
            data: self.data.clone(),
            copy: true,
        }
    }
}

impl Drop for Counted {
    fn drop(&mut self) {
        if self.copy {
            LIVE_COPIES.fetch_sub(1, ::std::sync::atomic::Ordering::SeqCst);
        }
    }
}

impl super::map::ByteSize for Counted {
    fn byte_size(&self) -> usize {
        self.data.len()
    }
}

/// Saving, expiring and flushing copy one value at a time, not all of them before the first write.
#[tokio::test]
async fn storage_passes_do_not_copy_every_value_at_once() -> TestResult {
    let postgres = PostgresServer::start().await?;
    let storage = super::Storage::new(Some(&postgres.url), Duration::from_secs(5), 16).await?;
    let map = super::map::StorageMap::<StorageKey, Counted>::new(
        HOT_TTL,
        LOGICAL_TTL,
        LOGICAL_TTL,
        1000,
        usize::MAX,
        storage,
        Duration::from_secs(3600),
    );
    for id in 0..=199 {
        let value = Counted {
            data: vec![0; 64],
            copy: false,
        };
        map.set(super::test_support::counter_key([id; 32]), value, None)
            .await?;
    }

    map.save_new_entries().await;
    tokio::time::sleep(SETTLE).await;
    map.expire_hot_entries().await;

    let most = MOST_COPIES.load(::std::sync::atomic::Ordering::SeqCst);
    assert_eq!(map.entry_count(), 0, "the expiry pass should have run");
    assert!(most <= 2, "{most} copies existed at once");
    Ok(())
}
