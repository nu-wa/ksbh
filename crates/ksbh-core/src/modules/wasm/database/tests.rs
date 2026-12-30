#![expect(
    clippy::panic_in_result_fn,
    reason = "tests return Result for setup and assert on behavior"
)]

use ::std::{num::NonZeroUsize, sync::Arc, time::Duration};

use ksbh_modules_runtime::ksbh::module::types::DbValue;

use crate::storage::test_support::TestResult;

use super::{
    DatabaseError,
    test_support::{Fixture, run, text},
};

#[tokio::test]
async fn values_of_every_kind_come_back() -> TestResult {
    let fixture = Fixture::start().await?;
    let store = fixture.store(|_config| {}).await?;
    run(
        &store,
        "m",
        &["CREATE TABLE t (i bigint, s int, r float8, x text, b bytea, f bool, n text)"],
    )
    .await?;
    let values = vec![
        DbValue::Integer(7),
        DbValue::Integer(8),
        DbValue::Real(1.5),
        text("10.0.0.1"),
        DbValue::Blob(vec![0, 255]),
        DbValue::Integer(1),
        DbValue::Null,
    ];
    let insert = "INSERT INTO t VALUES ($1, $2, $3, $4, $5, $6, $7)";
    let changed = store.execute("m", insert.into(), values.clone()).await?;
    let select = "SELECT * FROM t WHERE x = $1 -- with a comment";
    let rows = store
        .query("m", select.into(), vec![text("10.0.0.1")])
        .await?;
    let trailing = store.query("m", "SELECT 1;\n".into(), vec![]).await?;

    assert_eq!(changed, 1);
    assert_eq!(rows, vec![values]);
    assert_eq!(trailing, vec![vec![DbValue::Integer(1)]]);
    Ok(())
}

#[tokio::test]
async fn statements_in_the_wrong_place_or_shape_are_refused() -> TestResult {
    let fixture = Fixture::start().await?;
    let store = fixture.store(|_config| {}).await?;
    run(
        &store,
        "m",
        &["CREATE TABLE t (a int)", "CREATE SEQUENCE s"],
    )
    .await?;

    for sql in ["INSERT INTO t VALUES (1)", "SELECT nextval('s')"] {
        let result = store.query("m", sql.into(), vec![]).await;
        assert_eq!(result, Err(DatabaseError::Denied), "{sql}");
    }
    for sql in [
        "SELECT 1; DROP TABLE t",
        "SELECT 1) AS a UNION ALL (SELECT 2",
        "SELECT now()",
        "SELECT * FROM missing",
    ] {
        let result = store.query("m", sql.into(), vec![]).await;
        assert!(
            matches!(result, Err(DatabaseError::InvalidStatement(_))),
            "{sql}: {result:?}"
        );
    }
    for (sql, params) in [
        ("SELECT 1", vec![]),
        ("INSERT INTO t VALUES ($1)", vec![text("x")]),
        ("INSERT INTO t VALUES ($1)", vec![]),
    ] {
        let result = store.execute("m", sql.into(), params).await;
        assert!(
            matches!(result, Err(DatabaseError::InvalidStatement(_))),
            "{sql}: {result:?}"
        );
    }
    Ok(())
}

#[tokio::test]
async fn an_answer_over_the_limits_is_refused() -> TestResult {
    let fixture = Fixture::start().await?;
    let store = fixture
        .store(|config| {
            config.max_rows = NonZeroUsize::MIN.saturating_add(9);
            config.max_result_bytes = NonZeroUsize::MIN.saturating_add(9_999);
            // Making the huge value takes the server a while.
            config.timeout = Duration::from_secs(10);
        })
        .await?;
    for sql in [
        "SELECT generate_series(1, 11)",
        "SELECT repeat('a', 6000) UNION ALL SELECT repeat('a', 6000)",
        // One value alone, far over the limit.
        "SELECT repeat('a', 50000000)",
    ] {
        let result = store.query("m", sql.into(), vec![]).await;
        assert_eq!(result, Err(DatabaseError::TooLarge), "{sql}");
    }
    store.query("m", "SELECT 1".into(), vec![]).await?;
    Ok(())
}

#[tokio::test]
async fn a_schema_cannot_grow_past_its_limit_and_can_be_emptied() -> TestResult {
    let fixture = Fixture::start().await?;
    let store = fixture
        .store(|config| config.max_bytes = NonZeroUsize::MIN.saturating_add(256 * 1024 - 1))
        .await?;
    run(&store, "m", &["CREATE TABLE t (a text)"]).await?;
    let insert = "INSERT INTO t SELECT md5(random()::text) FROM generate_series(1, 500)";
    let mut last = Ok(0);
    for _ in 0..40 {
        last = store.execute("m", insert.into(), vec![]).await;
        if last.is_err() {
            break;
        }
    }
    assert_eq!(last, Err(DatabaseError::Full));
    run(&store, "m", &["DELETE FROM t", "DROP TABLE t"]).await?;
    run(&store, "m", &["CREATE TABLE t (a text)", insert]).await?;
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn modules_together_keep_to_the_connection_limit() -> TestResult {
    let fixture = Fixture::start().await?;
    let store = fixture
        .store(|config| {
            config.max_connections = NonZeroUsize::MIN.saturating_add(1);
            // Setting up the five modules' roles on a busy runner can take several seconds, and the
            // test is about the number of connections, not about how long they take.
            config.timeout = Duration::from_secs(30);
        })
        .await?;
    let store = Arc::new(store);
    let tasks: Vec<_> = (0..30)
        .map(|n| {
            let store = store.clone();
            tokio::spawn(async move {
                let module = format!("m{}", n % 5);
                store.query(&module, "SELECT 1".into(), vec![]).await
            })
        })
        .collect();
    let open = r"SELECT count(*) FROM pg_stat_activity WHERE usename LIKE 'ksbh\_%'";
    let mut most = 0;
    for task in tasks {
        most = most.max(fixture.count(open).await?);
        task.await??;
    }
    most = most.max(fixture.count(open).await?);
    assert!(most <= 2, "{most} connections were open");
    Ok(())
}

#[tokio::test]
async fn instances_share_a_module_and_modules_do_not_share() -> TestResult {
    let fixture = Fixture::start().await?;
    let one = fixture.store(|_config| {}).await?;
    let two = fixture.store(|_config| {}).await?;
    let setup = ["CREATE TABLE t (a int)", "INSERT INTO t VALUES (1)"];
    run(&one, "ban-list", &setup).await?;

    let select = "SELECT a FROM t";
    let seen = two.query("ban-list", select.into(), vec![]).await?;
    assert_eq!(seen, vec![vec![DbValue::Integer(1)]]);
    // Still works after the second instance logged the module in.
    one.query("ban-list", select.into(), vec![]).await?;
    // Names that differ only in punctuation are different modules.
    let other = one.query("ban_list", select.into(), vec![]).await;
    assert!(
        matches!(other, Err(DatabaseError::InvalidStatement(_))),
        "{other:?}"
    );
    Ok(())
}

#[tokio::test]
async fn a_cached_answer_lasts_until_it_runs_out_or_the_module_writes() -> TestResult {
    let fixture = Fixture::start().await?;
    let store = fixture.store(|_config| {}).await?;
    run(&store, "m", &["CREATE TABLE t (a int)"]).await?;
    let select = "SELECT a FROM t";
    let age = Duration::from_millis(300);

    let empty = store.query_cached("m", select.into(), vec![], age).await?;
    // A change from outside KSBH, like another instance or an operator, is not seen yet.
    let outside = format!(
        "INSERT INTO {}.t VALUES (1)",
        fixture
            .admin
            .query_one(
                "SELECT nspname FROM pg_namespace WHERE nspname LIKE 'ksbh_m_%'",
                &[]
            )
            .await?
            .try_get::<_, String>(0)?
    );
    fixture.admin.batch_execute(&outside).await?;
    let still_empty = store.query_cached("m", select.into(), vec![], age).await?;
    tokio::time::sleep(age + Duration::from_millis(100)).await;
    let fresh = store.query_cached("m", select.into(), vec![], age).await?;

    // A change through `execute` drops the answer at once.
    store
        .query_cached("m", select.into(), vec![], Duration::from_secs(30))
        .await?;
    run(&store, "m", &["INSERT INTO t VALUES (2)"]).await?;
    let after_write = store
        .query_cached("m", select.into(), vec![], Duration::from_secs(30))
        .await?;

    assert!(empty.is_empty());
    assert!(still_empty.is_empty());
    assert_eq!(fresh.len(), 1);
    assert_eq!(after_write.len(), 2);
    Ok(())
}
