#![expect(
    clippy::panic_in_result_fn,
    reason = "tests return Result for setup and assert on behavior"
)]

//! Many clients changing the same data at once, against a real Postgres. These guard the storage
//! having no global lock: nothing is lost, nothing removed comes back, and one slow Postgres call
//! does not stall unrelated work.

use ::std::{sync::Arc, time::Instant};

use tokio::time::Duration;

use super::{
    StorageKey,
    test_support::{
        Counter, HOT_TTL, LOGICAL_TTL, PostgresServer, SETTLE, TestResult, counter_key, key,
        map_on, map_with, raw_connection, stored,
    },
};

const COMMAND_TIMEOUT: Duration = Duration::from_millis(300);

fn identity(n: u32) -> [u8; 32] {
    let mut identity = [0u8; 32];
    identity[..4].copy_from_slice(&n.to_le_bytes());
    identity
}

/// Every concurrent `observe` of one identity is counted, with Postgres behind the map.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_observes_of_one_identity_lose_nothing() -> TestResult {
    let postgres = PostgresServer::start().await?;
    let map = Arc::new(map_on(&postgres.url, LOGICAL_TTL).await?);
    let counter = Arc::new(Counter::new(map));

    let mut tasks = Vec::new();
    for _ in 0..50 {
        let counter = counter.clone();
        tasks.push(tokio::spawn(async move {
            for _ in 0..40 {
                counter.observe(identity(1), 3).await;
            }
        }));
    }
    for task in tasks {
        task.await?;
    }

    assert_eq!(counter.score(identity(1)).await, 50 * 40 * 3);
    Ok(())
}

/// The same count when the first read of the identity has to come from Postgres, and the expiry pass
/// keeps moving entries to Postgres while the observes run.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn observes_survive_the_expiry_pass_running_alongside() -> TestResult {
    let postgres = PostgresServer::start().await?;
    let map = Arc::new(map_on(&postgres.url, HOT_TTL).await?);
    let counter = Arc::new(Counter::new(map.clone()));
    counter.observe(identity(2), 1000).await;
    tokio::time::sleep(SETTLE).await;
    map.expire_hot_entries().await;

    let sweeper = {
        let map = map.clone();
        tokio::spawn(async move {
            for _ in 0..20 {
                map.expire_hot_entries().await;
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
    };
    let mut tasks = Vec::new();
    for _ in 0..20 {
        let counter = counter.clone();
        tasks.push(tokio::spawn(async move {
            for _ in 0..25 {
                counter.observe(identity(2), 2).await;
                tokio::time::sleep(Duration::from_millis(1)).await;
            }
        }));
    }
    for task in tasks {
        task.await?;
    }
    sweeper.await?;

    assert_eq!(counter.score(identity(2)).await, 1000 + 20 * 25 * 2);
    Ok(())
}

/// A `get` of a key that is only in Postgres must not bring back a key that a concurrent `delete`
/// removed. Repeated, because the race window is small.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_read_never_brings_back_a_deleted_key() -> TestResult {
    let postgres = PostgresServer::start().await?;
    let map = Arc::new(map_on(&postgres.url, HOT_TTL).await?);
    let mut conn = raw_connection(&postgres.url).await?;

    for round in 0..60u8 {
        map.set(key(round), vec![round], None).await?;
        tokio::time::sleep(SETTLE).await;
        map.expire_hot_entries().await;

        let reader = {
            let map = map.clone();
            tokio::spawn(async move { map.get(&key(round)).await })
        };
        let deleter = {
            let map = map.clone();
            tokio::spawn(async move { map.delete(&key(round)).await })
        };
        reader.await?;
        deleter.await?;

        assert_eq!(map.get(&key(round)).await, None, "round {round}");
        assert!(!stored(&mut conn, &key(round)).await?, "round {round}");
    }
    Ok(())
}

/// Reads that copy a persisted value into memory must not let two takers both win.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn takes_racing_with_reads_still_have_one_winner() -> TestResult {
    let postgres = PostgresServer::start().await?;
    let map = Arc::new(map_on(&postgres.url, HOT_TTL).await?);

    for round in 0..30u8 {
        map.set(key(round), vec![round], None).await?;
        tokio::time::sleep(SETTLE).await;
        map.expire_hot_entries().await;

        let mut takers = Vec::new();
        let mut readers = Vec::new();
        for _ in 0..6 {
            let taking = map.clone();
            takers.push(tokio::spawn(async move { taking.take(&key(round)).await }));
            let reading = map.clone();
            readers.push(tokio::spawn(async move { reading.get(&key(round)).await }));
        }
        let mut winners = 0;
        for taker in takers {
            if taker.await??.is_some() {
                winners += 1;
            }
        }
        for reader in readers {
            reader.await?;
        }
        assert_eq!(winners, 1, "round {round}");
        assert_eq!(map.get(&key(round)).await, None, "round {round}");
    }
    Ok(())
}

/// The expiry pass writing an entry to Postgres must not undo a `take` that happens at the same time.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_expiry_pass_does_not_bring_back_a_taken_key() -> TestResult {
    let postgres = PostgresServer::start().await?;
    let map = Arc::new(map_on(&postgres.url, HOT_TTL).await?);
    let mut conn = raw_connection(&postgres.url).await?;

    for round in 0..40u8 {
        map.set(key(round), vec![round], None).await?;
        tokio::time::sleep(SETTLE).await;

        let sweeper = {
            let map = map.clone();
            tokio::spawn(async move { map.expire_hot_entries().await })
        };
        let taker = {
            let map = map.clone();
            tokio::spawn(async move { map.take(&key(round)).await })
        };
        sweeper.await?;
        assert_eq!(taker.await??, Some(vec![round]), "round {round}");

        assert_eq!(map.get(&key(round)).await, None, "round {round}");
        assert!(!stored(&mut conn, &key(round)).await?, "round {round}");
    }
    Ok(())
}

/// A read that has to wait for a slow Postgres does not hold up reads, writes or counter updates
/// of other keys.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_slow_postgres_read_does_not_stall_other_keys() -> TestResult {
    let postgres = PostgresServer::start().await?;
    let map = Arc::new(map_with(&postgres.url, LOGICAL_TTL, LOGICAL_TTL, COMMAND_TIMEOUT).await?);
    let counter = Counter::new(map.clone());
    map.set(key(1), vec![1], None).await?;
    counter.observe(identity(9), 1).await;

    postgres.pause()?;
    let stuck = {
        let map = map.clone();
        tokio::spawn(async move { map.get(&key(200)).await })
    };
    tokio::time::sleep(Duration::from_millis(50)).await;

    let started = Instant::now();
    map.set(key(2), vec![2], None).await?;
    assert_eq!(map.get(&key(1)).await, Some(vec![1]));
    counter.observe(identity(9), 4).await;
    let elapsed = started.elapsed();
    postgres.resume()?;
    stuck.await?;

    assert!(
        elapsed < COMMAND_TIMEOUT / 2,
        "other keys waited {elapsed:?} behind a slow read"
    );
    Ok(())
}

/// Unrelated reads that all miss are served in parallel, not one Postgres round trip at a time.
/// With the table locked, Postgres must see every read waiting at the same moment.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn reads_of_missing_keys_run_in_parallel() -> TestResult {
    const READS: u32 = 8;
    let patient = Duration::from_secs(30);
    let postgres = PostgresServer::start().await?;
    let map = Arc::new(map_with(&postgres.url, LOGICAL_TTL, LOGICAL_TTL, patient).await?);
    let blocker = raw_connection(&postgres.url).await?;

    // The first round opens the connections. In the second only the reads themselves can wait.
    for round in 0..2 {
        blocker
            .batch_execute("BEGIN; LOCK TABLE ksbh_storage IN ACCESS EXCLUSIVE MODE")
            .await?;
        let mut reads = Vec::new();
        for n in 0..READS {
            let map = map.clone();
            let id = counter_key(identity(round * READS + n));
            reads.push(tokio::spawn(async move { map.get(&id).await }));
        }

        let started = Instant::now();
        let mut waiting = 0i64;
        while waiting < i64::from(READS) && started.elapsed() < patient / 2 {
            tokio::time::sleep(Duration::from_millis(10)).await;
            waiting = blocker
                .query_one("SELECT count(*) FROM pg_locks WHERE NOT granted", &[])
                .await?
                .try_get(0)?;
        }
        blocker.batch_execute("ROLLBACK").await?;
        for read in reads {
            assert_eq!(read.await?, None);
        }
        assert_eq!(waiting, i64::from(READS), "reads waiting in round {round}");
    }
    Ok(())
}

/// A `set` that lands while a `take` of the same key is in progress is not removed by that take.
/// The take returns the value it read, and the new value is still readable afterwards.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_set_during_a_take_survives_the_take() -> TestResult {
    let postgres = PostgresServer::start().await?;
    let map = Arc::new(map_on(&postgres.url, LOGICAL_TTL).await?);

    for round in 0..200u8 {
        map.set(key(round), vec![1], None).await?;
        let taking = {
            let map = map.clone();
            tokio::spawn(async move { map.take(&key(round)).await })
        };
        let setting = {
            let map = map.clone();
            tokio::spawn(async move { map.set(key(round), vec![2], None).await })
        };
        let taken = taking.await??;
        setting.await??;

        match taken {
            // The take ran first: the set is the value left behind.
            Some(value) if value == vec![1] => {
                assert_eq!(map.get(&key(round)).await, Some(vec![2]), "round {round}");
            }
            // The set ran first: the take returned the new value, so nothing is left.
            Some(value) if value == vec![2] => {
                assert_eq!(map.get(&key(round)).await, None, "round {round}");
            }
            other => panic!("round {round}: take returned {other:?}"),
        }
        map.delete(&key(round)).await;
    }
    Ok(())
}

/// Deleting an unrelated key while a score is being loaded from Postgres must not reset that score.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn deletes_of_other_keys_do_not_reset_a_persisted_score() -> TestResult {
    let postgres = PostgresServer::start().await?;
    let map = Arc::new(map_on(&postgres.url, HOT_TTL).await?);
    let counter = Counter::new(map.clone());
    for n in 0..300 {
        counter.observe(identity(n), 1000).await;
    }
    tokio::time::sleep(SETTLE).await;
    map.expire_hot_entries().await;

    let mut deleters = Vec::new();
    for id in 0..8u8 {
        let map = map.clone();
        deleters.push(tokio::spawn(async move {
            loop {
                let unrelated = StorageKey::ModuleShared {
                    module_name: "unrelated".to_string(),
                    key: id.to_string(),
                };
                map.delete(&unrelated).await;
            }
        }));
    }
    for n in 0..300 {
        counter.observe(identity(n), 1).await;
    }
    for deleter in deleters {
        deleter.abort();
    }

    let mut reset = 0;
    for n in 0..300 {
        if counter.score(identity(n)).await != 1001 {
            reset += 1;
        }
    }
    assert_eq!(reset, 0, "{reset} of 300 persisted scores were lost");
    Ok(())
}
