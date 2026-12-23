//! What a component's imports say about the capabilities it uses.

use ksbh_modules_runtime::prelude::Capability;

/// The capability an import needs, `Some(None)` for an import that needs none, and `None` for an
/// import KSBH does not provide.
pub(super) fn capability_of(import: &str) -> Option<Option<Capability>> {
    Some(match import {
        "ksbh:module/storage" => Some(Capability::Storage),
        "ksbh:module/client" => Some(Capability::Client),
        "ksbh:module/files" | "ksbh:module/data" => Some(Capability::Files),
        "ksbh:module/files-write" => Some(Capability::FilesWrite),
        "ksbh:module/database" => Some(Capability::Database),
        "ksbh:module/database-write" => Some(Capability::DatabaseWrite),
        "ksbh:module/http" => Some(Capability::OutboundHttp),
        "ksbh:module/log" => Some(Capability::Logging),

        "wasi:random/random" => Some(Capability::SecureRandom),

        // std imports these on its own, depending on compiler flags. Reading the wall
        // clock is checked for the `clock` capability when it is called, and the
        // insecure seed only seeds `HashMap`.
        "wasi:random/insecure-seed" | "wasi:clocks/wall-clock" | "wasi:clocks/monotonic-clock" => {
            None
        }

        "ksbh:module/types" | "wasi:io/error" | "wasi:io/poll" | "wasi:io/streams" => None,

        "wasi:cli/environment"
        | "wasi:cli/exit"
        | "wasi:cli/stdin"
        | "wasi:cli/stdout"
        | "wasi:cli/stderr"
        | "wasi:cli/terminal-input"
        | "wasi:cli/terminal-output"
        | "wasi:cli/terminal-stdin"
        | "wasi:cli/terminal-stdout"
        | "wasi:cli/terminal-stderr" => None,

        _ => return None,
    })
}
