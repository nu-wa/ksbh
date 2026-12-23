#![expect(
    clippy::panic_in_result_fn,
    reason = "tests return Result for setup and assert on behavior"
)]

//! Postgres failures and concurrent use, against a real Postgres. The Postgres container is frozen with
//! `docker pause`, so commands really time out, and resumed with `docker unpause`.

use ::std::{sync::Arc, time::Instant};

use tokio::time::Duration;

use super::{
    StorageKey,
    test_support::{
        HOT_TTL, LOGICAL_TTL, PostgresServer, SETTLE, TestResult, key, map_on, map_with,
        raw_connection, stored,
    },
};

const COMMAND_TIMEOUT: Duration = Duration::from_millis(300);

#[tokio::test]
async fn writes_complete_in_memory_during_an_outage() -> TestResult {
    let postgres = PostgresServer::start().await?;
    let map = map_with(&postgres.url, LOGICAL_TTL, LOGICAL_TTL, COMMAND_TIMEOUT).await?;

    postgres.pause()?;
    let written = map.set(key(2), vec![2], None).await;
    let read_back = map.get(&key(2)).await;
    postgres.resume()?;

    written.unwrap();
    assert_eq!(read_back, Some(vec![2]));
    Ok(())
}

/// A persist that fails leaves the entry in memory, and a later pass writes it once Postgres is back.
#[tokio::test]
async fn failed_persist_keeps_the_entry_and_retries_after_recovery() -> TestResult {
    let postgres = PostgresServer::start().await?;
    let map = map_with(&postgres.url, HOT_TTL, LOGICAL_TTL, COMMAND_TIMEOUT).await?;
    map.set(key(1), vec![1], None).await?;
    tokio::time::sleep(SETTLE).await;

    postgres.pause()?;
    map.expire_hot_entries().await;
    postgres.resume()?;
    assert_eq!(map.entry_count(), 1, "a failed persist must keep the entry");

    map.expire_hot_entries().await;
    assert_eq!(map.entry_count(), 0);
    let mut conn = raw_connection(&postgres.url).await?;
    assert!(stored(&mut conn, &key(1)).await?);
    Ok(())
}

/// A value that is only in Postgres must not be taken for absent and replaced while it is away.
#[tokio::test]
async fn an_update_fails_while_a_stored_value_cannot_be_read() -> TestResult {
    let postgres = PostgresServer::start().await?;
    let writer = map_on(&postgres.url, LOGICAL_TTL).await?;
    let map = map_with(&postgres.url, LOGICAL_TTL, LOGICAL_TTL, COMMAND_TIMEOUT).await?;
    writer.set(key(1), vec![1], None).await?;
    writer.save_new_entries().await;

    postgres.pause()?;
    let updated = map.update(key(1), None, |_| Some(vec![2])).await;
    postgres.resume()?;

    assert!(updated.err().is_some());
    assert_eq!(map.get(&key(1)).await, Some(vec![1]));
    Ok(())
}

/// While Postgres is unreachable, a value that is only in Postgres reads as absent, not as an error. The
/// read returns within the command timeout, and the value is back once Postgres recovers.
#[tokio::test]
async fn read_during_an_outage_gives_up_within_the_timeout() -> TestResult {
    let postgres = PostgresServer::start().await?;
    let map = map_with(&postgres.url, HOT_TTL, LOGICAL_TTL, COMMAND_TIMEOUT).await?;
    map.set(key(1), vec![1], None).await?;
    tokio::time::sleep(SETTLE).await;
    map.expire_hot_entries().await;

    postgres.pause()?;
    let started = Instant::now();
    let during = map.get(&key(1)).await;
    let elapsed = started.elapsed();
    postgres.resume()?;

    assert_eq!(during, None);
    assert!(elapsed < COMMAND_TIMEOUT * 4, "read took {elapsed:?}");
    assert_eq!(map.get(&key(1)).await, Some(vec![1]));
    Ok(())
}

/// `take` on a value that is not yet in Postgres fails during an outage and keeps the value, so it can
/// still be taken after recovery.
#[tokio::test]
async fn take_during_an_outage_fails_and_keeps_the_value() -> TestResult {
    let postgres = PostgresServer::start().await?;
    let map = map_with(&postgres.url, LOGICAL_TTL, LOGICAL_TTL, COMMAND_TIMEOUT).await?;
    map.set(key(1), vec![3], None).await?;

    postgres.pause()?;
    let during = map.take(&key(1)).await;
    postgres.resume()?;

    during.unwrap_err();
    assert_eq!(map.take(&key(1)).await?, Some(vec![3]));
    assert_eq!(map.take(&key(1)).await?, None);
    Ok(())
}

/// A shutdown flush against a dead Postgres gives up after the first failed write instead of
/// waiting out every entry, and a later flush still writes the entries once Postgres is back.
#[tokio::test]
async fn flush_during_an_outage_stops_after_the_first_failed_write() -> TestResult {
    let postgres = PostgresServer::start().await?;
    let map = map_with(&postgres.url, LOGICAL_TTL, LOGICAL_TTL, COMMAND_TIMEOUT).await?;
    for id in 0..10u8 {
        map.set(key(id), vec![id], None).await?;
    }

    postgres.pause()?;
    let started = Instant::now();
    map.save_new_entries().await;
    let elapsed = started.elapsed();
    postgres.resume()?;

    assert!(
        elapsed < COMMAND_TIMEOUT * 4,
        "flush took {elapsed:?} for 10 entries"
    );
    map.save_new_entries().await;
    let mut conn = raw_connection(&postgres.url).await?;
    for id in 0..10u8 {
        assert!(stored(&mut conn, &key(id)).await?);
    }
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_sets_and_gets_on_one_map_all_succeed() -> TestResult {
    let postgres = PostgresServer::start().await?;
    let map = Arc::new(map_on(&postgres.url, LOGICAL_TTL).await?);
    let mut tasks = Vec::new();
    for worker in 0..20u8 {
        let map = map.clone();
        tasks.push(tokio::spawn(async move {
            let mut failures = 0usize;
            for n in 0..20u8 {
                let storage_key = StorageKey::ModuleShared {
                    module_name: format!("worker-{worker}"),
                    key: n.to_string(),
                };
                if map
                    .set(storage_key.clone(), vec![worker, n], None)
                    .await
                    .is_err()
                {
                    failures += 1;
                }
                if map.get(&storage_key).await != Some(vec![worker, n]) {
                    failures += 1;
                }
            }
            failures
        }));
    }

    let mut failures = 0usize;
    for task in tasks {
        failures += task.await?;
    }
    assert_eq!(failures, 0);
    assert_eq!(map.entry_count(), 400);
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_takes_of_one_persisted_key_have_one_winner() -> TestResult {
    let postgres = PostgresServer::start().await?;
    let map = Arc::new(map_on(&postgres.url, HOT_TTL).await?);
    map.set(key(1), vec![1], None).await?;
    tokio::time::sleep(SETTLE).await;
    map.expire_hot_entries().await;

    let mut tasks = Vec::new();
    for _ in 0..10 {
        let map = map.clone();
        tasks.push(tokio::spawn(async move { map.take(&key(1)).await }));
    }

    let mut winners = 0usize;
    for task in tasks {
        if task.await??.is_some() {
            winners += 1;
        }
    }
    assert_eq!(winners, 1);
    Ok(())
}

/// A value persisted by one replica can be taken by only one of two replicas, because the take is
/// a single atomic `DELETE ... RETURNING` in Postgres.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_persisted_value_is_taken_once_across_replicas() -> TestResult {
    let postgres = PostgresServer::start().await?;
    let writer = map_on(&postgres.url, HOT_TTL).await?;
    writer.set(key(1), vec![1], None).await?;
    tokio::time::sleep(SETTLE).await;
    writer.expire_hot_entries().await;

    let replica_a = Arc::new(map_on(&postgres.url, HOT_TTL).await?);
    let replica_b = Arc::new(map_on(&postgres.url, HOT_TTL).await?);
    let (taken_a, taken_b) = tokio::join!(
        tokio::spawn({
            let replica = replica_a.clone();
            async move { replica.take(&key(1)).await }
        }),
        tokio::spawn({
            let replica = replica_b.clone();
            async move { replica.take(&key(1)).await }
        }),
    );
    let winners = [taken_a??, taken_b??]
        .iter()
        .filter(|outcome| outcome.is_some())
        .count();
    assert_eq!(winners, 1);
    Ok(())
}
