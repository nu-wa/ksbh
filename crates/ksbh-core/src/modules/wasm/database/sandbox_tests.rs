#![expect(
    clippy::panic_in_result_fn,
    reason = "tests return Result for setup and assert on behavior"
)]

//! What a module that means harm can try.

use ::std::time::Duration;

use crate::storage::test_support::TestResult;

use super::{
    DatabaseError,
    test_support::{Fixture, run},
};

#[tokio::test]
async fn a_module_cannot_reach_outside_its_schema() -> TestResult {
    let fixture = Fixture::start().await?;
    let store = fixture.store(|_config| {}).await?;
    run(&store, "victim", &["CREATE TABLE secrets (a int)"]).await?;
    let victim: String = fixture
        .admin
        .query_one(
            "SELECT role FROM ksbh_module_roles WHERE role LIKE 'ksbh_victim_%'",
            &[],
        )
        .await?
        .try_get(0)?;

    let become_other = format!("SET ROLE \"{victim}\"");
    for sql in [
        "DELETE FROM public.ksbh_storage",
        "UPDATE public.ksbh_module_roles SET password = 'x'",
        "CREATE TABLE public.t (a int)",
        "CREATE ROLE intruder",
        "SET ROLE ksbh",
        "COPY (SELECT 1) TO '/tmp/stolen'",
        "COPY (SELECT 1) TO PROGRAM 'id'",
        "DO $$ BEGIN PERFORM pg_read_file('/etc/passwd'); END $$",
        &become_other,
    ] {
        let result = store.execute("m", sql.into(), vec![]).await;
        assert_eq!(result, Err(DatabaseError::Denied), "{sql}");
    }
    let other = format!("SELECT * FROM \"{victim}\".secrets");
    for sql in [
        other.as_str(),
        "SELECT * FROM public.ksbh_module_roles",
        "SELECT pg_read_file('/etc/passwd')",
    ] {
        let result = store.query("m", sql.into(), vec![]).await;
        assert_eq!(result, Err(DatabaseError::Denied), "{sql}");
    }
    Ok(())
}

#[tokio::test]
async fn nothing_a_module_changes_about_its_session_or_role_lasts() -> TestResult {
    let fixture = Fixture::start().await?;
    let store = fixture.store(|_config| {}).await?;
    run(
        &store,
        "m",
        &[
            "CREATE TEMP TABLE scratch (a int)",
            "DO $$ BEGIN PERFORM pg_advisory_lock(hashtext('ksbh_modules')); END $$",
            "DO $$ BEGIN EXECUTE format('ALTER ROLE %I SET statement_timeout = 0', current_user); END $$",
            "DO $$ BEGIN EXECUTE format('ALTER ROLE %I PASSWORD ''mine''', current_user); END $$",
        ],
    )
    .await?;
    let locks = "SELECT count(*) FROM pg_locks WHERE locktype = 'advisory'";
    assert_eq!(fixture.count(locks).await?, 0);
    let scratch = store
        .query("m", "SELECT * FROM scratch".into(), vec![])
        .await;
    assert!(matches!(scratch, Err(DatabaseError::InvalidStatement(_))));

    // A restart of KSBH: the password the module set is replaced.
    let restarted = fixture.store(|_config| {}).await?;
    let slow = "DO $$ BEGIN PERFORM pg_sleep(5); END $$";
    let slept = restarted.execute("m", slow.into(), vec![]).await;
    assert_eq!(slept, Err(DatabaseError::Timeout));
    Ok(())
}

#[tokio::test]
async fn a_statement_that_lifts_its_own_timeout_is_still_stopped() -> TestResult {
    let fixture = Fixture::start().await?;
    let store = fixture.store(|_config| {}).await?;
    let sql = "DO $$ BEGIN PERFORM set_config('statement_timeout', '0', false); \
               FOR i IN 1..1000 LOOP PERFORM pg_sleep(0.1); END LOOP; END $$";
    let result = store.execute("m", sql.into(), vec![]).await;
    assert_eq!(result, Err(DatabaseError::Timeout));

    tokio::time::sleep(Duration::from_secs(1)).await;
    let active =
        r"SELECT count(*) FROM pg_stat_activity WHERE usename LIKE 'ksbh\_%' AND state = 'active'";
    let running = fixture.count(active).await?;
    assert_eq!(running, 0, "the statement is still running on the server");
    store.query("m", "SELECT 1".into(), vec![]).await?;
    Ok(())
}
