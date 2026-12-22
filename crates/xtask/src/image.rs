use xshell::{Shell, cmd};

use crate::REPO_ROOT;

/// Builds the release image for this machine, tagged `ksbh:local`.
pub fn run() -> anyhow::Result<()> {
    let shell = Shell::new()?;
    shell.change_dir(REPO_ROOT);
    cmd!(
        shell,
        "docker buildx build --load --file docker/build/release.Dockerfile --tag ksbh:local ."
    )
    .run()?;
    Ok(())
}
