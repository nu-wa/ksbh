use xshell::{Shell, cmd};

use crate::REPO_ROOT;

/// Creates or deletes a kind cluster for manual testing. `e2e kind` manages its own.
/// The cluster gets its own kubeconfig, so the user's current kubectl context is not touched.
pub fn run(action: &str) -> anyhow::Result<()> {
    let shell = Shell::new()?;
    shell.change_dir(REPO_ROOT);
    let kubeconfig = "target/kind-dev.kubeconfig";
    shell.create_dir("target")?;
    match action {
        "up" => {
            cmd!(
                shell,
                "kind create cluster --name ksbh-dev --kubeconfig {kubeconfig}"
            )
            .run()?;
            println!("\nuse it with: export KUBECONFIG={REPO_ROOT}/{kubeconfig}");
        }
        "down" => {
            cmd!(
                shell,
                "kind delete cluster --name ksbh-dev --kubeconfig {kubeconfig}"
            )
            .run()?;
        }
        _ => anyhow::bail!("unknown action `{action}`; expected `up` or `down`"),
    }
    Ok(())
}
