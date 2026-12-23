//! The Wasm modules that the drills load: the in-tree ones, and one that misbehaves on purpose.

use ::std::path::Path;

use xshell::{Shell, cmd};

use crate::{REPO_ROOT, bench::guests};

/// Each is a feature of `drill-module`, built as a module type of its own.
const MISBEHAVE_FEATURES: [&str; 4] = ["body", "response", "files", "database"];

/// Puts the modules into `target/drill/modules`. With `KSBH_MODULES` set, they come from that
/// directory and nothing is built.
pub fn prepare() -> anyhow::Result<()> {
    let modules = Path::new(REPO_ROOT).join("target/drill/modules");
    guests::prepare(&modules)?;

    let shell = Shell::new()?;
    shell.change_dir(REPO_ROOT);
    let prebuilt = ::std::env::var_os("KSBH_MODULES");
    let mut variants = vec![("guest".to_owned(), "misbehave.wasm".to_owned(), "")];
    for feature in MISBEHAVE_FEATURES {
        variants.push((
            format!("guest-{feature}"),
            format!("misbehave-{feature}.wasm"),
            feature,
        ));
    }
    for (folder, file, feature) in variants {
        if let Some(prebuilt) = &prebuilt {
            shell.copy_file(Path::new(prebuilt).join(&file), modules.join(&file))?;
            continue;
        }
        let target = format!("target/drill/{folder}");
        cmd!(shell, "cargo build --target wasm32-wasip2 --release --features {feature} --manifest-path crates/xtask/drill-module/Cargo.toml --target-dir {target}").run()?;
        shell.copy_file(
            format!("{target}/wasm32-wasip2/release/misbehave.wasm"),
            modules.join(&file),
        )?;
    }
    Ok(())
}
