+++
title = "SDK Reference"
weight = 20
path = "/docs/module-development/sdk-reference/"
[extra]
icon = "book-open"
description = "What a module can call"
+++

# SDK Reference

## The trait

```rust
pub trait Module {
    fn metadata() -> ModuleMetadata;
    fn validate_config(configuration: &[ModuleConfig]) -> Result<(), ModuleError>;
    fn handle(call: Call) -> Result<Outcome, ModuleError>;
}
```

`request_call(&call)` gives you the `RequestCall`, which holds the `request`, the instance's `configuration`, its `module_name`, the `callback_path` and, on `on-response`, the `response`.

## The request

| Field | Type |
|---|---|
| `method` | `Method` |
| `scheme` | `Scheme` |
| `authority`, `host` | `String` |
| `port` | `u16` |
| `path_and_query` | `String` |
| `query_parameters` | `Vec<QueryParameter>` |
| `headers` | `Vec<Header>` |
| `cookies` | `Vec<RequestCookie>` |
| `client_ip` | `String`, already resolved through [`proxy.trusted_proxies`](/docs/configuration/reference#configuration-reference--proxy) |
| `body` | `Option<Vec<u8>>`, present only with the `request-body` capability |

Copying `headers`, `cookies` and `query_parameters` into the module costs time on every call. List the ones you read in `module_metadata!`, and the others stay empty:

```rust
module_metadata! {
    mod_type: "block-curl",
    events: [BeforeRouting],
    capabilities: [Logging],
    reads: [Headers],   // Headers, Cookies, QueryParameters; `[]` for none
}
```

Leave `reads` out and the module gets all three. A module that reads a part it did not list sees an empty list and no error, so list every part you use.

## Helpers

| Function or macro | Result |
|---|---|
| `header(request, name)` | First header with that name, case-insensitive |
| `cookie(request, name)` | First cookie with that name |
| `config_value(configuration, name)` | A setting of this instance |
| `continue_request()` | Let the request through |
| `continue_with(operations)` | Let it through with header changes |
| `edit_response(operations)` | Change the response headers, in an `OnResponse` module |
| `set_header(name, value)` | A header operation for `continue_with` |
| `respond!(404)`, `respond!(200, text: "ok")` | Answer the request |
| `respond_html(status, html)`, `redirect(status, location)` | Answer the request |
| `log_error!`, `log_warn!`, `log_info!`, `log_debug!` | Log through KSBH |

## Capabilities

Declare what you use in `module_metadata!`. KSBH also inspects the component's imports and refuses to load a module that imports more than it declares. The clock is the exception: it is checked when it is called, not at load.

| Capability | Gives you |
|---|---|
| `logging` | `log` |
| `storage` | `storage::session_*` and `storage::shared_*`, a key-value store with TTLs |
| `client` | `client::get`, `client::fingerprints`, `client::add`, `client::signal` |
| `outbound-http` | `http::fetch` |
| `clock` | The wall clock (`std::time::SystemTime`) |
| `secure-random` | Cryptographic randomness from WASI |
| `files` | `files::read`, `files::names`, `data::match_ip` and `data::get`, on files in the folder the operator keeps for the module |
| `files-write` | `files_write::write` and `files_write::delete`. The operator has to allow it, see [Writing](#sdk-reference--writing) |
| `database` | `database::query` and `database::query_cached`, read-only statements on the module's [Postgres](https://www.postgresql.org/) schema |
| `database-write` | `database_write::execute`. The operator has to allow it, see [Database](#sdk-reference--database) |
| `request-body` | `request.body`, up to [`wasm.max_request_body_size`](/docs/configuration/reference#configuration-reference--wasm) |

## Storage

`session_get`, `session_set`, `session_delete` and `session_take` work on keys private to the client's KSBH session. `shared_get`, `shared_set` and `shared_delete` work on keys shared by all clients of the module. `shared_insert` stores a value only if the key is empty and returns `true` for exactly one of any number of concurrent callers on one instance, which is what you want for single-use tokens.

`session_renew` gives the client a new session ID and a new session cookie. Call it when the client gains privileges, such as after a login, so that a session ID someone else knew beforehand does not gain them too. Session values stored before the call, by any module, are no longer reachable; values stored after it belong to the new session.

## Files

With the `files` capability a module reads files from `<modules.data_directory>/<module name>/`, a folder KSBH creates and the operator fills. A module never gets a path, only names: plain names of letters, digits, `.`, `_` and `-`, not starting with a dot. Symlinks are refused, and so is a file over [`modules.files.max_file_bytes`](/docs/configuration/reference#configuration-reference--modules).

- `files::read(name)` returns the bytes, `files::names()` lists the files.
- `data::match_ip(file, address)` finds the longest network of a list of networks that holds `address` and returns its label, an empty string when the line has none. `data::get(file, key)` looks a key up in a file of `key value` lines.

KSBH keeps a file in memory while it is in use and checks it for changes every few seconds. If a new version does not parse, the old one is kept. Every call can fail with `not-found`, `too-large`, `invalid-name`, `invalid-format` or `host-failure`, so decide what your module does then. Files are per pod, so replicas see only their own.

## Writing

`files-write` lets a module replace and delete plain files in its own folder. `files_write::write(name, bytes)` replaces a file in one step, so a reader never sees half of it, and `files_write::delete(name)` removes one. The names follow the rules above. A file over `modules.files.max_file_bytes` is `too-large`, and a folder that would pass [`modules.files.max_folder_bytes`](/docs/configuration/reference#configuration-reference--modules) answers `full`. Operators can read and change the same files.

## Database

With `database` a module gets a Postgres schema of its own, which KSBH creates the first time it is needed, along with a login role that can use nothing else. A module never gets a connection, it sends statements:

- `database::query(sql, params)` runs a statement that changes nothing and returns its rows. `database_write::execute(sql, params)` runs a statement that returns no rows and returns the number of rows it changed. `params` fill the `$1`, `$2` placeholders.
- A value is `null`, `integer`, `real`, `text` or `blob`. Booleans come back as integers. Cast other columns, such as timestamps, `numeric` or `uuid`, to `text`.
- `database::query_cached(sql, params, max_age_seconds)` is `query` with an answer KSBH may reuse for up to `max_age_seconds` (at most 60) for the same statement and parameters, across every call and instance of the module. A change the module makes with `database_write::execute` drops its cached answers on that KSBH at once; a change on another KSBH shows up after `max_age_seconds` at most. Use it for data read on every request and changed rarely.
- One statement per call, in a transaction of its own. What the module's role may not do is refused with `denied`, and so is a change made through `query`.
- A statement is stopped after [`modules.database.timeout`](/docs/configuration/reference#configuration-reference--modules). A query answers at most [`modules.database.max_rows`](/docs/configuration/reference#configuration-reference--modules) rows and `max_result_bytes` bytes, or `too-large`. A statement that grows the schema past `max_bytes` is undone and answers `full`.

Create tables with `CREATE TABLE IF NOT EXISTS` before you use them. A database belongs to a module name, and every KSBH instance on the same Postgres sees it.

### What the operator sets up

A module with `database` needs [`storage.postgres_url`](/docs/configuration/reference#configuration-reference--storage), or it is not loaded and its failure policy applies. It needs Postgres 15 or newer. KSBH's account creates the roles, so give it `CREATEROLE` and a database of its own:

```sql
CREATE ROLE ksbh LOGIN PASSWORD '...' CREATEROLE;
CREATE DATABASE ksbh OWNER ksbh;
```

The passwords of the module roles are in the `ksbh_module_roles` table, which module roles cannot read.

The size limit counts tables, indexes and sequences. It does not count Postgres large objects, which a module can create, so only run modules you trust with `database-write`.

The write capabilities are not allowed by default. Add `files-write` and `database-write` to [`wasm.allowed_capabilities`](/docs/configuration/reference#configuration-reference--wasm) to use them, and KSBH warns at startup when you do.

## Client counters

```rust
use ksbh_modules_sdk::client;

let address = client::get(client::Scope::Address);
```

Scopes are `Session`, `Address` and `Network`. `get` returns `None` when the client has no such key, for example no session yet. The result has:

- `recent` and `history`: the same counters with a 10 second and a 10 minute half-life: `requests`, `success`, `client_errors`, `missing_paths`, `server_errors`, `blocked`
- `id`: an opaque identifier of the key
- `age_seconds` and `distinct_addresses`

For events only your module can see, `client::add(scope, "failed-login", 1.0)` and `client::signal(scope, "failed-login")` keep a named counter with a 10 minute half-life.

`client::fingerprints()` returns the [JA4](https://github.com/FoxIO-LLC/ja4) TLS fingerprint and the ASN, when the operator enabled [`proxy.ja4`](/docs/configuration/reference#configuration-reference--proxy) or [`proxy.asn_database`](/docs/configuration/reference#configuration-reference--proxy). Both are `None` otherwise.

## State between calls

KSBH reuses a module instance for many requests by default ([`wasm.reuse`](/docs/configuration/reference#configuration-reference--wasm)). Do not assume globals start fresh, and do not keep per-request data in them.
