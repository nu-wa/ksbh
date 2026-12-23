//! Moves values between modules and Postgres, within the limits on what a module may read.

use ::std::pin::pin;

use bytes::BytesMut;
use futures_util::TryStreamExt;
use tokio_postgres::{
    Client, Row,
    types::{IsNull, ToSql, Type, to_sql_checked},
};

use ksbh_modules_runtime::ksbh::module::types::DbValue;

use crate::configuration::ModuleDatabaseConfig;

use super::{DatabaseError, statement_error};

/// What the statement around a query puts in the error when a row is too big to be sent.
pub(super) const TOO_LARGE: &str = "ksbh_row_too_large";

/// A module's value, sent as whatever type the statement expects in that place.
#[derive(Debug)]
pub(super) struct Param(DbValue);

impl ToSql for Param {
    to_sql_checked!();

    fn to_sql(
        &self,
        ty: &Type,
        out: &mut BytesMut,
    ) -> Result<IsNull, Box<dyn ::std::error::Error + Sync + Send>> {
        match (&self.0, ty) {
            (DbValue::Null, _) => Ok(IsNull::Yes),
            (DbValue::Integer(n), &Type::INT2) => i16::try_from(*n)?.to_sql(ty, out),
            (DbValue::Integer(n), &Type::INT4) => i32::try_from(*n)?.to_sql(ty, out),
            (DbValue::Integer(n), &Type::INT8) => n.to_sql(ty, out),
            (DbValue::Integer(n), &Type::BOOL) => (*n != 0).to_sql(ty, out),
            (DbValue::Real(n), &Type::FLOAT4) => (*n as f32).to_sql(ty, out),
            (DbValue::Real(n), &Type::FLOAT8) => n.to_sql(ty, out),
            (DbValue::Text(text), ty) if <&str as ToSql>::accepts(ty) => {
                text.as_str().to_sql(ty, out)
            }
            (DbValue::Blob(bytes), &Type::BYTEA) => bytes.as_slice().to_sql(ty, out),
            (value, ty) => Err(format!("cannot send {value:?} as {ty}").into()),
        }
    }

    fn accepts(_ty: &Type) -> bool {
        true
    }
}

pub(super) fn params(values: Vec<DbValue>) -> Vec<Param> {
    values.into_iter().map(Param).collect()
}

/// The rows a query returns, refused as a whole when they are more than a module may read.
pub(super) async fn rows(
    client: &Client,
    sql: &str,
    values: Vec<DbValue>,
    config: &ModuleDatabaseConfig,
) -> Result<Vec<Vec<DbValue>>, DatabaseError> {
    let sql = sql.trim_end_matches([';', ' ', '\t', '\r', '\n']);
    // On its own first: a statement that is complete by itself cannot break out of the
    // parentheses below.
    if client
        .prepare(sql)
        .await
        .map_err(convert)?
        .columns()
        .is_empty()
    {
        return Err(DatabaseError::Denied);
    }
    // One huge value would be in KSBH's memory before it could be counted, so the server refuses
    // it. Text form is at most twice the value, for bytes, plus punctuation.
    let row_limit = config.max_result_bytes.get().saturating_mul(2) + 1024;
    let statement = client
        .prepare(&format!(
            "SELECT ksbh_row.* FROM (\n{sql}\n) AS ksbh_row WHERE CAST(CASE \
             WHEN octet_length(ksbh_row::text) > {row_limit} \
             THEN '{TOO_LARGE} ' || octet_length(ksbh_row::text) ELSE '1' END AS int) = 1"
        ))
        .await
        .map_err(convert)?;
    let mut stream = pin!(
        client
            .query_raw(&statement, params(values))
            .await
            .map_err(convert)?
    );
    let (mut found, mut bytes) = (Vec::new(), 0usize);
    while let Some(row) = stream.try_next().await.map_err(convert)? {
        let mut values = Vec::with_capacity(row.len());
        for index in 0..row.len() {
            let value = value(&row, index)?;
            bytes += match &value {
                DbValue::Text(text) => text.len(),
                DbValue::Blob(blob) => blob.len(),
                _ => 8,
            };
            values.push(value);
        }
        if found.len() >= config.max_rows.get() || bytes > config.max_result_bytes.get() {
            return Err(DatabaseError::TooLarge);
        }
        found.push(values);
    }
    Ok(found)
}

fn value(row: &Row, index: usize) -> Result<DbValue, DatabaseError> {
    let Some(column) = row.columns().get(index) else {
        return Err(DatabaseError::HostFailure);
    };
    let value = match *column.type_() {
        Type::BOOL => row
            .try_get::<_, Option<bool>>(index)
            .map(|v| v.map(|v| DbValue::Integer(v.into()))),
        Type::INT2 => row
            .try_get::<_, Option<i16>>(index)
            .map(|v| v.map(|v| DbValue::Integer(v.into()))),
        Type::INT4 => row
            .try_get::<_, Option<i32>>(index)
            .map(|v| v.map(|v| DbValue::Integer(v.into()))),
        Type::INT8 => row
            .try_get::<_, Option<i64>>(index)
            .map(|v| v.map(DbValue::Integer)),
        Type::FLOAT4 => row
            .try_get::<_, Option<f32>>(index)
            .map(|v| v.map(|v| DbValue::Real(v.into()))),
        Type::FLOAT8 => row
            .try_get::<_, Option<f64>>(index)
            .map(|v| v.map(DbValue::Real)),
        Type::TEXT | Type::VARCHAR | Type::BPCHAR | Type::NAME | Type::UNKNOWN => row
            .try_get::<_, Option<String>>(index)
            .map(|v| v.map(DbValue::Text)),
        Type::BYTEA => row
            .try_get::<_, Option<Vec<u8>>>(index)
            .map(|v| v.map(DbValue::Blob)),
        ref other => {
            return Err(DatabaseError::InvalidStatement(format!(
                "column `{}` is a {other}, cast it to text",
                column.name()
            )));
        }
    };
    Ok(value.map_err(convert)?.unwrap_or(DbValue::Null))
}

pub(in crate::modules::wasm) fn convert(error: tokio_postgres::Error) -> DatabaseError {
    if let Some(db) = error.as_db_error() {
        return statement_error(db.code(), db.message());
    }
    if error.is_closed() {
        tracing::warn!(%error, "module database failed");
        return DatabaseError::HostFailure;
    }
    // Wrong number of values, or a value that cannot be sent as the type asked for.
    DatabaseError::InvalidStatement(error.to_string())
}
