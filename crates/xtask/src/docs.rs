use xshell::{Shell, cmd};

use crate::REPO_ROOT;

/// Builds the docs site into `docs/public`, or serves it with live reload.
pub fn run(shell: &Shell, serve: bool) -> anyhow::Result<()> {
    let _dir = shell.push_dir(::std::path::Path::new(REPO_ROOT).join("docs"));
    let action = if serve { "serve" } else { "build" };
    cmd!(shell, "ddc {action}").run()?;
    Ok(())
}
