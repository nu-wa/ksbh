use xshell::{Shell, cmd};

pub const CHART_DIR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../charts/ksbh");

/// Lints the Helm chart and renders it in both provider modes. Renders are discarded;
/// the command fails when either step fails.
pub fn run() -> anyhow::Result<()> {
    let shell = Shell::new()?;
    cmd!(shell, "helm lint {CHART_DIR}").run()?;
    for mode in ["kubernetes", "file"] {
        let set = format!("configProvider.mode={mode}");
        let rendered = cmd!(shell, "helm template ksbh {CHART_DIR} --set {set}")
            .quiet()
            .read()?;
        for manifest in rendered.split("\n---") {
            anyhow::ensure!(
                !manifest.contains("type: LoadBalancer") || !manifest.contains("prometheus"),
                "the LoadBalancer Service exposes the metrics port:\n{manifest}"
            );
        }
        println!("rendered chart with configProvider.mode={mode}");
    }
    Ok(())
}
