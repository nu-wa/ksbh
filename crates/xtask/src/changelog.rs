use xshell::{Shell, cmd};

use crate::REPO_ROOT;

/// Prints the changelog entries for everything since the last tag. Writes nothing.
pub fn run() -> anyhow::Result<()> {
    let shell = Shell::new()?;
    shell.change_dir(REPO_ROOT);
    cmd!(shell, "git-cliff --unreleased").run()?;
    Ok(())
}
