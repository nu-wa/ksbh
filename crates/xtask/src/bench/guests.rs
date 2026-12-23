use ::std::path::Path;

use anyhow::Context as _;
use xshell::{Shell, cmd};

use crate::REPO_ROOT;

/// Cargo packages of the in-tree module components.
const GUEST_PACKAGES: [&str; 7] = [
    "ban-list",
    "ip-filter",
    "oidc",
    "proof-of-work",
    "rate-limit",
    "robots-txt",
    "scanner",
];

/// Output file names of `GUEST_PACKAGES`, as cargo writes them under `target/wasm32-wasip2/release`.
const GUEST_FILES: [&str; 7] = [
    "ban_list.wasm",
    "ip_filter.wasm",
    "oidc.wasm",
    "proof_of_work.wasm",
    "rate_limit.wasm",
    "robots_txt.wasm",
    "scanner.wasm",
];

/// Copies the module components into `modules_dir`, the only directory the ksbh process loads modules
/// from. With `KSBH_MODULES` set, they come from that directory and nothing is built.
pub fn prepare(modules_dir: &Path) -> anyhow::Result<()> {
    let built = match ::std::env::var_os("KSBH_MODULES") {
        Some(prebuilt) => Path::new(REPO_ROOT).join(prebuilt),
        None => {
            let shell = Shell::new()?;
            shell.change_dir(REPO_ROOT);
            let packages = GUEST_PACKAGES.iter().flat_map(|name| ["-p", *name]);
            cmd!(shell, "cargo build --target wasm32-wasip2 --release")
                .args(packages)
                .run()?;
            Path::new(REPO_ROOT).join("target/wasm32-wasip2/release")
        }
    };

    ::std::fs::create_dir_all(modules_dir)?;
    for file in GUEST_FILES {
        ::std::fs::copy(built.join(file), modules_dir.join(file))
            .with_context(|| format!("no {file} in {}", built.display()))?;
    }
    Ok(())
}
