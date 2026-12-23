#![expect(
    clippy::panic_in_result_fn,
    reason = "tests return Result for setup and assert on behavior"
)]

//! Several maps on one Postgres, as with several KSBH instances or a restart.

use ::std::sync::Arc;

use tokio::time::Duration;

use super::test_support::{
    Counter, HOT_TTL, LOGICAL_TTL, PostgresServer, SETTLE, TestResult, key, map_on, raw_connection,
    stored,
};

/// A process restart: values saved at shutdown are read by a new map on the same Postgres.
#[tokio::test]
async fn entries_survive_a_restart_through_flush_and_reload() -> TestResult {
    let postgres = PostgresServer::start().await?;
    let before_restart = map_on(&postgres.url, HOT_TTL).await?;
    before_restart.set(key(1), vec![4, 2], None).await?;
    before_restart.save_new_entries().await;
    drop(before_restart);

    let after_restart = map_on(&postgres.url, HOT_TTL).await?;
    assert_eq!(after_restart.get(&key(1)).await, Some(vec![4, 2]));
    Ok(())
}

#[tokio::test]
async fn replicas_see_entries_persisted_by_another_instance() -> TestResult {
    let postgres = PostgresServer::start().await?;
    let writer = map_on(&postgres.url, HOT_TTL).await?;
    let reader = map_on(&postgres.url, HOT_TTL).await?;
    writer.set(key(1), vec![9], None).await?;

    tokio::time::sleep(SETTLE).await;
    writer.expire_hot_entries().await;

    assert_eq!(reader.get(&key(1)).await, Some(vec![9]));
    Ok(())
}

/// Documents the current race. Two replicas read the same empty base before either persists, and
/// each adds 10. Both writes land in Postgres, so one overwrites the other and the stored score is 10,
/// not 20. This test fails once updates are atomic in Postgres, which is the intended change.
#[tokio::test]
async fn concurrent_updates_across_replicas_are_lost() -> TestResult {
    let postgres = PostgresServer::start().await?;
    let identity = [3; 32];
    let replica_a = Arc::new(map_on(&postgres.url, HOT_TTL).await?);
    let replica_b = Arc::new(map_on(&postgres.url, HOT_TTL).await?);
    let counter_a = Counter::new(replica_a.clone());
    let counter_b = Counter::new(replica_b.clone());

    counter_a.observe(identity, 10).await;
    counter_b.observe(identity, 10).await;

    tokio::time::sleep(SETTLE).await;
    replica_a.expire_hot_entries().await;
    replica_b.expire_hot_entries().await;

    let reader = Counter::new(Arc::new(map_on(&postgres.url, HOT_TTL).await?));
    assert_eq!(reader.score(identity).await, 10);
    Ok(())
}

/// A logout on one replica must not be undone by another one that only read the session.
#[tokio::test]
async fn a_deleted_entry_is_not_written_back_by_a_replica_that_read_it() -> TestResult {
    let postgres = PostgresServer::start().await?;
    let owner = map_on(&postgres.url, HOT_TTL).await?;
    let at_shutdown = map_on(&postgres.url, LOGICAL_TTL).await?;
    let at_expiry = map_on(&postgres.url, HOT_TTL).await?;
    owner.set(key(1), vec![1], None).await?;
    owner.save_new_entries().await;
    assert_eq!(at_shutdown.get(&key(1)).await, Some(vec![1]));
    assert_eq!(at_expiry.get(&key(1)).await, Some(vec![1]));

    owner.delete(&key(1)).await;
    at_shutdown.save_new_entries().await;
    tokio::time::sleep(SETTLE).await;
    at_expiry.expire_hot_entries().await;

    let mut conn = raw_connection(&postgres.url).await?;
    assert!(!stored(&mut conn, &key(1)).await?);
    Ok(())
}

/// Postgres does not expire rows by itself.
#[tokio::test]
async fn the_expiry_pass_removes_expired_rows() -> TestResult {
    let postgres = PostgresServer::start().await?;
    let map = map_on(&postgres.url, HOT_TTL).await?;
    map.set(key(1), vec![1], Some(Duration::from_millis(300)))
        .await?;
    map.save_new_entries().await;
    let mut conn = raw_connection(&postgres.url).await?;
    assert!(stored(&mut conn, &key(1)).await?);

    tokio::time::sleep(Duration::from_millis(400)).await;
    // A map that never held the key, as after a restart.
    map_on(&postgres.url, HOT_TTL)
        .await?
        .expire_hot_entries()
        .await;

    assert!(!stored(&mut conn, &key(1)).await?);
    Ok(())
}

/// Replicas that start together all create the table.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn replicas_starting_at_once_all_connect() -> TestResult {
    let postgres = PostgresServer::start().await?;
    let tasks: Vec<_> = (0..8)
        .map(|_| {
            let url = postgres.url.clone();
            tokio::spawn(async move {
                super::Storage::new(Some(&url), Duration::from_secs(5), 16)
                    .await
                    .map(drop)
            })
        })
        .collect();
    for task in tasks {
        task.await??;
    }
    Ok(())
}

/// Longer than the default `revalidate_after`.
const REVALIDATED: Duration = Duration::from_millis(2_200);

#[tokio::test]
async fn a_replica_stops_using_what_another_one_deleted_or_changed() -> TestResult {
    let postgres = PostgresServer::start().await?;
    let one = map_on(&postgres.url, LOGICAL_TTL).await?;
    let two = map_on(&postgres.url, LOGICAL_TTL).await?;
    one.set(key(1), vec![1], None).await?;
    one.set(key(2), vec![1], None).await?;
    one.save_new_entries().await;
    assert_eq!(two.get(&key(1)).await, Some(vec![1]));
    assert_eq!(two.get(&key(2)).await, Some(vec![1]));

    one.delete(&key(1)).await;
    one.set(key(2), vec![2], None).await?;
    one.save_new_entries().await;
    tokio::time::sleep(REVALIDATED).await;

    assert_eq!(two.get(&key(1)).await, None);
    assert_eq!(two.get(&key(2)).await, Some(vec![2]));
    Ok(())
}

#[tokio::test]
async fn a_value_one_replica_took_cannot_be_taken_from_another_one_s_memory() -> TestResult {
    let postgres = PostgresServer::start().await?;
    let one = map_on(&postgres.url, LOGICAL_TTL).await?;
    let two = map_on(&postgres.url, LOGICAL_TTL).await?;
    one.set(key(1), vec![1], None).await?;
    one.save_new_entries().await;
    assert_eq!(two.get(&key(1)).await, Some(vec![1]));

    assert_eq!(one.take(&key(1)).await?, Some(vec![1]));
    assert_eq!(two.take(&key(1)).await?, None);
    Ok(())
}

#[tokio::test]
async fn an_update_does_not_bring_back_what_another_replica_deleted() -> TestResult {
    let postgres = PostgresServer::start().await?;
    let one = map_on(&postgres.url, LOGICAL_TTL).await?;
    let two = map_on(&postgres.url, LOGICAL_TTL).await?;
    one.set(key(1), vec![1], None).await?;
    one.save_new_entries().await;
    assert_eq!(two.get(&key(1)).await, Some(vec![1]));
    one.delete(&key(1)).await;
    tokio::time::sleep(REVALIDATED).await;

    two.update(key(1), None, |current| {
        Some(current.cloned().unwrap_or_else(|| vec![9]))
    })
    .await?;

    assert_eq!(two.get(&key(1)).await, Some(vec![9]));
    Ok(())
}

#[tokio::test]
async fn a_cached_value_stays_usable_while_postgres_is_away() -> TestResult {
    let postgres = PostgresServer::start().await?;
    let map = map_on(&postgres.url, LOGICAL_TTL).await?;
    map.set(key(1), vec![1], None).await?;
    map.save_new_entries().await;
    tokio::time::sleep(REVALIDATED).await;

    postgres.pause()?;
    let during = map.get(&key(1)).await;
    postgres.resume()?;

    assert_eq!(during, Some(vec![1]));
    Ok(())
}
