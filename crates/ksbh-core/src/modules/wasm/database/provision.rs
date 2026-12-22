//! Creates a module's role and schema. The role's password is kept in a table only KSBH can read,
//! so every KSBH on the database logs the module in the same way.

use sha2::{Digest, Sha256};

use crate::storage::Storage;

use super::{DatabaseError, failed};

/// Returns the module's role, which is also its schema's name, and the role's password.
pub(super) async fn role(
    storage: &Storage,
    module: &str,
) -> Result<(String, String), DatabaseError> {
    let broken = |error: tokio_postgres::Error| failed(error.into());
    let mut connection = storage.connection().await.map_err(failed)?;
    // Rolled back when dropped, so a failure never leaves the pooled connection mid-way.
    let transaction = connection.transaction().await.map_err(broken)?;
    transaction
        .batch_execute(
            "SET LOCAL client_min_messages = warning;
             SELECT pg_advisory_xact_lock(hashtext('ksbh_modules'));
             CREATE TABLE IF NOT EXISTS ksbh_module_roles (
                 role text PRIMARY KEY, password text NOT NULL)",
        )
        .await
        .map_err(broken)?;
    let server = transaction
        .query_one(
            "SELECT current_database()::text, current_setting('server_version_num')::int",
            &[],
        )
        .await
        .map_err(broken)?;
    // Before 15, every role may create tables in the `public` schema.
    if server.try_get::<_, i32>(1).map_err(broken)? < 150_000 {
        tracing::error!("module databases need Postgres 15 or newer");
        return Err(DatabaseError::HostFailure);
    }

    // Roles belong to the whole server, so the name has to tell databases apart.
    let database: String = server.try_get(0).map_err(broken)?;
    let digest = Sha256::digest(format!("{database}/{module}"));
    let readable: String = module
        .chars()
        .take(40)
        .map(|c| match c {
            'a'..='z' | '0'..='9' => c,
            'A'..='Z' => c.to_ascii_lowercase(),
            _ => '_',
        })
        .collect();
    let suffix: String = digest.iter().take(4).map(|b| format!("{b:02x}")).collect();
    let role = format!("ksbh_{readable}_{suffix}");

    let fresh = format!(
        "{}{}",
        uuid::Uuid::new_v4().simple(),
        uuid::Uuid::new_v4().simple()
    );
    transaction
        .execute(
            "INSERT INTO ksbh_module_roles VALUES ($1, $2) ON CONFLICT DO NOTHING",
            &[&role, &fresh],
        )
        .await
        .map_err(broken)?;
    let password: String = transaction
        .query_one(
            "SELECT password FROM ksbh_module_roles WHERE role = $1",
            &[&role],
        )
        .await
        .map_err(broken)?
        .try_get(0)
        .map_err(broken)?;
    let exists = transaction
        .query_opt("SELECT 1 FROM pg_roles WHERE rolname = $1", &[&role])
        .await
        .map_err(broken)?
        .is_some();

    // The name is made of letters, digits and `_`, and the password of hex digits.
    let verb = if exists { "ALTER" } else { "CREATE" };
    transaction
        .batch_execute(&format!(
            "{verb} ROLE \"{role}\" LOGIN PASSWORD '{password}';
             ALTER ROLE \"{role}\" RESET ALL;
             GRANT \"{role}\" TO CURRENT_USER;
             CREATE SCHEMA IF NOT EXISTS \"{role}\" AUTHORIZATION \"{role}\""
        ))
        .await
        .map_err(broken)?;
    transaction.commit().await.map_err(broken)?;
    Ok((role, password))
}
