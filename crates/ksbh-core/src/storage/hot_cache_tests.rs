#![expect(
    clippy::panic_in_result_fn,
    reason = "tests return Result for setup and assert on behavior"
)]

//! Time-based behaviour of the hot cache, tested with Tokio's paused clock. These run without
//! Postgres: a memory-only `Storage` makes no network calls.

use ::std::error::Error;

use tokio::time::Duration;

use super::{Storage, StorageKey, StorageMap, StorageMapError, test_support::key};

type TestResult = Result<(), Box<dyn Error>>;

const HOUR: Duration = Duration::from_secs(3600);
const DAY: Duration = Duration::from_secs(86400);

const TEST_CAP: usize = 1_000;

async fn capped_map(max_entries: usize) -> Result<StorageMap<StorageKey, Vec<u8>>, Box<dyn Error>> {
    let storage = Storage::new(None, Duration::from_secs(1), 1).await?;
    Ok(StorageMap::new(
        HOUR,
        DAY,
        DAY,
        max_entries,
        usize::MAX,
        storage,
        HOUR,
    ))
}

async fn memory_map() -> Result<StorageMap<StorageKey, Vec<u8>>, Box<dyn Error>> {
    capped_map(TEST_CAP).await
}

/// Memory-only mode keeps hot-expired entries until their logical TTL or the entry cap, so module
/// sessions (for example a one-day proof-of-work completion) survive idle periods.
#[tokio::test(start_paused = true)]
async fn memory_only_keeps_hot_expired_entries_until_logical_expiry() -> TestResult {
    let map = memory_map().await?;
    map.set(key(1), vec![1], None).await?;

    tokio::time::advance(2 * HOUR).await;
    map.expire_hot_entries().await;

    assert_eq!(map.entry_count(), 1);
    assert_eq!(map.get(&key(1)).await, Some(vec![1]));
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn logical_expiry_removes_entries_in_memory_mode() -> TestResult {
    let map = memory_map().await?;
    map.set(key(1), vec![1], None).await?;

    tokio::time::advance(DAY + Duration::from_secs(1)).await;
    map.expire_hot_entries().await;

    assert_eq!(map.entry_count(), 0);
    assert_eq!(map.get(&key(1)).await, None);
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn explicit_ttl_is_honoured() -> TestResult {
    let map = memory_map().await?;
    map.set(key(1), vec![1], Some(Duration::from_secs(10)))
        .await?;

    tokio::time::advance(Duration::from_secs(9)).await;
    assert_eq!(map.get(&key(1)).await, Some(vec![1]));

    tokio::time::advance(Duration::from_secs(2)).await;
    assert_eq!(map.get(&key(1)).await, None);
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn zero_ttl_is_rejected() -> TestResult {
    let map = memory_map().await?;
    let result = map.set(key(1), vec![1], Some(Duration::ZERO)).await;
    assert!(matches!(result, Err(StorageMapError::InvalidTTL)));
    Ok(())
}

/// With a cap of 100, inserting into a full map evicts the 10 least recently used entries at once.
/// An entry read just before the insert survives.
#[tokio::test(start_paused = true)]
async fn memory_cap_evicts_least_recently_used_in_batches() -> TestResult {
    let map = capped_map(100).await?;
    for id in 0..100 {
        map.set(key(id), vec![id], None).await?;
        tokio::time::advance(Duration::from_secs(1)).await;
    }

    // Reading key 0 makes it the most recently used entry.
    assert_eq!(map.get(&key(0)).await, Some(vec![0]));
    tokio::time::advance(Duration::from_secs(1)).await;

    map.set(key(100), vec![100], None).await?;

    assert_eq!(map.entry_count(), 91);
    assert_eq!(map.get(&key(0)).await, Some(vec![0]));
    for id in 1..=10 {
        assert_eq!(map.get(&key(id)).await, None);
    }
    assert_eq!(map.get(&key(11)).await, Some(vec![11]));
    assert_eq!(map.get(&key(100)).await, Some(vec![100]));
    Ok(())
}

/// Updating a key that is already present does not need room, so nothing is evicted at the cap.
#[tokio::test(start_paused = true)]
async fn updating_an_existing_key_at_the_cap_evicts_nothing() -> TestResult {
    let map = capped_map(3).await?;
    for id in 0..3 {
        map.set(key(id), vec![id], None).await?;
    }

    map.set(key(1), vec![11], None).await?;

    assert_eq!(map.entry_count(), 3);
    assert_eq!(map.get(&key(0)).await, Some(vec![0]));
    assert_eq!(map.get(&key(1)).await, Some(vec![11]));
    Ok(())
}

/// Values are limited by size as well as by count, and the bytes of what is evicted are given back.
#[tokio::test(start_paused = true)]
async fn memory_is_capped_in_bytes_not_only_entries() -> TestResult {
    let storage = Storage::new(None, Duration::from_secs(1), 1).await?;
    let map: StorageMap<StorageKey, Vec<u8>> =
        StorageMap::new(HOUR, DAY, DAY, TEST_CAP, 10 * 1024, storage, HOUR);
    for id in 0..100 {
        map.set(key(id), vec![0; 1024], None).await?;
        tokio::time::advance(Duration::from_millis(10)).await;
    }

    assert!(map.entry_count() <= 10, "{} entries", map.entry_count());
    assert!(map.held_bytes() <= 10 * 1024, "{} bytes", map.held_bytes());
    assert_eq!(map.get(&key(99)).await.map(|value| value.len()), Some(1024));

    // Replacing a value and removing one both change the count.
    map.set(key(99), vec![0; 10], None).await?;
    assert_eq!(
        map.take(&key(98)).await?.map(|value| value.len()),
        Some(1024)
    );
    assert_eq!(map.held_bytes(), (map.entry_count() - 1) * 1024 + 10);
    Ok(())
}

/// Growing values that are already stored counts against the byte cap, and an update never evicts
/// the entry it is changing.
#[tokio::test(start_paused = true)]
async fn growing_stored_values_stays_under_the_byte_cap() -> TestResult {
    let storage = Storage::new(None, Duration::from_secs(1), 1).await?;
    let map: StorageMap<StorageKey, Vec<u8>> =
        StorageMap::new(HOUR, DAY, DAY, TEST_CAP, 10 * 1024, storage, HOUR);
    for id in 0..10 {
        map.set(key(id), vec![0; 1024], None).await?;
        tokio::time::advance(Duration::from_millis(10)).await;
    }
    for id in 0..10 {
        map.set(key(id), vec![0; 5 * 1024], None).await?;
        tokio::time::advance(Duration::from_millis(10)).await;
    }
    assert!(map.held_bytes() <= 15 * 1024, "{} bytes", map.held_bytes());

    // key(0) is the oldest entry, so it is the first victim of any eviction.
    let map: StorageMap<StorageKey, Vec<u8>> = StorageMap::new(
        HOUR,
        DAY,
        DAY,
        TEST_CAP,
        10 * 1024,
        Storage::new(None, Duration::from_secs(1), 1).await?,
        Duration::from_secs(3600),
    );
    for id in 0..10 {
        map.set(key(id), vec![id; 1024], None).await?;
        tokio::time::advance(Duration::from_millis(10)).await;
    }
    map.update(key(0), None, |current| {
        let mut value = current.cloned().unwrap_or_default();
        value.push(1);
        Some(value)
    })
    .await?;
    assert_eq!(map.get(&key(0)).await.map(|value| value.len()), Some(1025));
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn an_update_that_changes_nothing_leaves_the_lifetime_alone() -> TestResult {
    let storage = Storage::new(None, Duration::from_secs(1), 1).await?;
    let map = StorageMap::<StorageKey, Vec<u8>>::new(
        HOUR,
        DAY,
        DAY,
        TEST_CAP,
        10 * 1024,
        storage,
        Duration::from_secs(3600),
    );
    let minute = Some(Duration::from_secs(60));
    map.set(key(1), vec![1], minute).await?;
    tokio::time::advance(Duration::from_secs(40)).await;
    map.update(key(1), minute, |_| None).await?;
    tokio::time::advance(Duration::from_secs(40)).await;
    assert_eq!(map.get(&key(1)).await, None);
    Ok(())
}
