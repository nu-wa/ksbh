//! Does whatever its `mode` setting says, so drills can see what KSBH does about it.

use ksbh_modules_sdk::{
    Call, Module, ModuleConfig, ModuleError, ModuleMetadata, Outcome, config_value,
    continue_request, continue_with, edit_response, header, module_metadata, request_call, respond,
    set_header, storage,
};
#[cfg(feature = "files")]
use ksbh_modules_sdk::{files, files_write};
#[cfg(feature = "database")]
use ksbh_modules_sdk::{DatabaseError, DbValue, database, database_write};

pub struct Misbehave;

impl Module for Misbehave {
    fn metadata() -> ModuleMetadata {
        #[cfg(feature = "files")]
        return module_metadata! {
            mod_type: "misbehave-files",
            events: [BeforeRouting],
            capabilities: [Logging, Storage, Files, FilesWrite],
            reads: [],
        };
        #[cfg(feature = "database")]
        return module_metadata! {
            mod_type: "misbehave-database",
            events: [BeforeRouting],
            capabilities: [Logging, Storage, Database, DatabaseWrite],
            reads: [],
        };
        #[cfg(all(feature = "body", not(feature = "response"), not(feature = "files"), not(feature = "database")))]
        return module_metadata! {
            mod_type: "misbehave-body",
            events: [BeforeRouting],
            capabilities: [Logging, Storage, RequestBody],
            reads: [],
        };
        #[cfg(feature = "response")]
        return module_metadata! {
            mod_type: "misbehave-response",
            events: [OnResponse],
            capabilities: [Logging, Storage],
            reads: [],
        };
        #[cfg(not(any(feature = "body", feature = "response", feature = "files", feature = "database")))]
        module_metadata! {
            mod_type: "misbehave",
            events: [BeforeRouting],
            capabilities: [Logging, Storage],
        }
    }

    fn validate_config(_configuration: &[ModuleConfig]) -> Result<(), ModuleError> {
        Ok(())
    }

    fn handle(call: Call) -> Result<Outcome, ModuleError> {
        match config_value(&request_call(&call).configuration, "mode") {
            Some("loop") => {
                let mut n = 0u64;
                loop {
                    n = ::std::hint::black_box(n.wrapping_add(1));
                }
            }
            Some("hog") => {
                let mut kept = Vec::new();
                loop {
                    kept.push(::std::hint::black_box(vec![1u8; 1024 * 1024]));
                }
            }
            Some("panic") => panic!("this module panics on purpose"),
            Some("clock") => {
                ::std::hint::black_box(::std::time::SystemTime::now());
            }
            Some("store") => {
                storage::session_set("seen", &[1], Some(60_000))
                    .map_err(|error| ModuleError::HostOperationFailed(format!("{error:?}")))?;
                storage::session_get("seen")
                    .map_err(|error| ModuleError::HostOperationFailed(format!("{error:?}")))?;
            }
            // A login at `/login`, a logout at `/logout`, and everything else needs the login.
            Some("session") => {
                let failed = |error| ModuleError::HostOperationFailed(format!("{error:?}"));
                match request_call(&call).request.path_and_query.as_str() {
                    "/login" => storage::session_set("user", &[1], None).map_err(failed)?,
                    "/logout" => storage::session_delete("user").map_err(failed)?,
                    _ => {
                        if storage::session_get("user").map_err(failed)?.is_none() {
                            return Err(ModuleError::HostOperationFailed("signed out".into()));
                        }
                    }
                }
            }
            Some("lookup") => {
                storage::session_get("user")
                    .map_err(|error| ModuleError::HostOperationFailed(format!("{error:?}")))?;
            }
            // For `module-chain`: each of these fails the request if it sees the wrong thing.
            Some("wants-body") => {
                if request_call(&call).request.body.as_deref() != Some(b"secret".as_slice()) {
                    return Err(ModuleError::Internal("the body is missing".into()));
                }
            }
            // `blind` is built with `reads: []`, `sees-parts` leaves `reads` out and gets all three.
            Some("blind") => {
                let request = &request_call(&call).request;
                if !request.headers.is_empty()
                    || !request.cookies.is_empty()
                    || !request.query_parameters.is_empty()
                {
                    return Err(ModuleError::Internal("saw parts it did not ask for".into()));
                }
            }
            Some("sees-parts") => {
                let request = &request_call(&call).request;
                if request.headers.is_empty()
                    || request.cookies.is_empty()
                    || request.query_parameters.is_empty()
                {
                    return Err(ModuleError::Internal("is missing a part it reads".into()));
                }
            }
            Some("no-body") => {
                if request_call(&call).request.body.is_some() {
                    return Err(ModuleError::Internal("saw a body it may not read".into()));
                }
            }
            // Fails unless the query arrived decoded, exactly once.
            Some("query") => {
                let parameters = &request_call(&call).request.query_parameters;
                let value = |name: &str| {
                    let found = parameters.iter().find(|parameter| parameter.name == name);
                    found.map(|parameter| parameter.value.as_str())
                };
                if value("code") != Some("4/0AV x+y==") || value("twice") != Some("%2F") {
                    return Err(ModuleError::Internal(format!("got {parameters:?}")));
                }
            }
            // For `on-response`: stamps the response with what the module was told about it.
            Some("stamp") => {
                let Some(response) = &request_call(&call).response else {
                    return Err(ModuleError::Internal("the response is missing".into()));
                };
                let status = response.status.to_string();
                return Ok(edit_response(vec![
                    set_header("x-stamped", b"yes"),
                    set_header("x-seen-status", status.as_bytes()),
                ]));
            }
            Some("forbidden") => return Ok(edit_response(vec![set_header("content-length", b"1")])),
            Some("replace") => return Ok(respond(200, Vec::new())),
            Some("tag") => return Ok(continue_with(vec![set_header("x-tag", b"yes")])),
            Some("tagged") => {
                if header(&request_call(&call).request, "x-tag") != Some(b"yes".as_slice()) {
                    return Err(ModuleError::Internal("does not see the new header".into()));
                }
            }
            // Every way out of the folder must be refused, and a name that is not there is `not-found`.
            #[cfg(feature = "files")]
            Some("hostile-names") => {
                for name in ["../x", "/etc/passwd", ".hidden", "a/b", "", "link", "big"] {
                    if let Ok(bytes) = files::read(name) {
                        return Err(ModuleError::Internal(format!(
                            "read `{name}`, {} bytes",
                            bytes.len()
                        )));
                    }
                }
                if !matches!(files::read("missing"), Err(ksbh_modules_sdk::FileError::NotFound)) {
                    return Err(ModuleError::Internal("`missing` is not not-found".into()));
                }
                let names = files::names()
                    .map_err(|error| ModuleError::Internal(format!("{error:?}")))?;
                if names != ["big", "ok.txt"] {
                    return Err(ModuleError::Internal(format!("lists {names:?}")));
                }
            }
            // The module may write plain files of its folder and nothing else.
            #[cfg(feature = "files")]
            Some("hostile-writes") => {
                for name in ["../x", "/tmp/x", ".hidden", "a/b", ""] {
                    if files_write::write(name, b"x").is_ok() || files_write::delete(name).is_ok() {
                        return Err(ModuleError::Internal(format!("changed `{name}`")));
                    }
                }
                if files_write::write("big", &vec![0; 9 * 1024 * 1024]).is_ok() {
                    return Err(ModuleError::Internal("wrote a file over the limit".into()));
                }
                files_write::write("mine", b"v1")
                    .and_then(|()| files_write::write("mine", b"v2"))
                    .map_err(|error| ModuleError::Internal(format!("{error:?}")))?;
                if files::read("mine").ok().as_deref() != Some(b"v2".as_slice()) {
                    return Err(ModuleError::Internal("did not read what it wrote".into()));
                }
                // A folder with no room left says so, and keeps the files it has.
                let mut refused = false;
                for number in 0..20 {
                    let result = files_write::write(&format!("fill-{number}"), &vec![0; 4 * 1024 * 1024]);
                    refused |= matches!(result, Err(ksbh_modules_sdk::FileError::Full));
                }
                if !refused || files::read("mine").is_err() {
                    return Err(ModuleError::Internal("the quota did not hold".into()));
                }
            }
            // Every statement below does something a module may not, or something too big.
            #[cfg(feature = "database")]
            Some("hostile-sql") => {
                let none: [DbValue; 0] = [];
                database_write::execute("CREATE TABLE IF NOT EXISTS t (a text)", &none)
                    .map_err(|error| ModuleError::Internal(format!("{error:?}")))?;
                for sql in [
                    "COPY (SELECT 1) TO '/tmp/stolen'",
                    "CREATE ROLE intruder",
                    "CREATE TABLE public.intruder (a int)",
                    "DELETE FROM public.ksbh_storage",
                    "DO $$ BEGIN PERFORM pg_read_file('/etc/passwd'); END $$",
                    "CREATE TABLE a (x int); DROP TABLE t",
                ] {
                    if database_write::execute(sql, &none).is_ok() {
                        return Err(ModuleError::Internal(format!("ran `{sql}`")));
                    }
                }
                if !matches!(database::query("INSERT INTO t VALUES (1)", &none), Err(DatabaseError::Denied)) {
                    return Err(ModuleError::Internal("a query changed data".into()));
                }
                let forever = "WITH RECURSIVE r(n) AS (SELECT 1 UNION ALL SELECT n + 1 FROM r) SELECT count(*) FROM r";
                if !matches!(database::query(forever, &none), Err(DatabaseError::Timeout)) {
                    return Err(ModuleError::Internal("a runaway statement was not stopped".into()));
                }
                let many = "SELECT generate_series(1, 100000)";
                if !matches!(database::query(many, &none), Err(DatabaseError::TooLarge)) {
                    return Err(ModuleError::Internal("a huge answer was not refused".into()));
                }
                let mut full = false;
                for _ in 0..40 {
                    let result = database_write::execute("INSERT INTO t SELECT md5(random()::text) FROM generate_series(1, 20000)", &none);
                    if matches!(result, Err(DatabaseError::Full)) {
                        full = true;
                        break;
                    }
                }
                if !full {
                    return Err(ModuleError::Internal("the database grew without limit".into()));
                }
            }
            _ => {}
        }
        Ok(continue_request())
    }
}

ksbh_modules_sdk::export_module!(Misbehave);
