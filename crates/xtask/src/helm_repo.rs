use xshell::{Shell, cmd};

use crate::REPO_ROOT;

/// Builds the static Helm repository in `dist/helm-repo`: every release that is already
/// published, plus, with `add_current`, the chart in `charts/ksbh` if it is new. A published
/// version is never rebuilt. Prereleases are dropped, so only the one added now is left. `version`
/// replaces the chart's version and appVersion. Returns whether a chart was added.
pub fn run(shell: &Shell, add_current: bool, version: Option<&str>) -> anyhow::Result<bool> {
    let _dir = shell.push_dir(REPO_ROOT);
    let url = shell
        .var("KSBH_HELM_REPO_URL")
        .unwrap_or_else(|_| "https://charts.ksbh.rs".to_owned());
    let out = "dist/helm-repo";
    shell.remove_path(out)?;
    shell.create_dir(format!("{out}/css"))?;
    let work = shell.create_temp_dir()?;
    let published = work.path().join("published.yaml");
    let new = work.path().join("new");
    shell.create_dir(&new)?;

    // No fallback if this fails: publishing without the old index would drop every old version.
    cmd!(shell, "curl -fsS --retry 3 -o {published} {url}/index.yaml").run()?;
    let mut index: serde_json::Value = serde_yaml_bw::from_str(&shell.read_file(&published)?)?;
    let Some(entries) = index
        .pointer_mut("/entries/ksbh")
        .and_then(serde_json::Value::as_array_mut)
    else {
        anyhow::bail!("{url}/index.yaml lists no ksbh chart");
    };
    // A prerelease has a `-` in its version. Dropping it here keeps it out of the merged index too.
    entries.retain(|entry| {
        entry
            .get("version")
            .and_then(serde_json::Value::as_str)
            .is_some_and(|version| !version.contains('-'))
    });
    shell.write_file(&published, serde_yaml_bw::to_string(&index)?)?;
    let entries = index
        .pointer("/entries/ksbh")
        .and_then(serde_json::Value::as_array)
        .into_iter()
        .flatten();
    for entry in entries {
        let Some(version) = entry.get("version").and_then(serde_json::Value::as_str) else {
            anyhow::bail!("an entry in {url}/index.yaml has no version");
        };
        let file = format!("ksbh-{version}.tgz");
        cmd!(shell, "curl -fsS --retry 3 -o {out}/{file} {url}/{file}").run()?;
    }

    let mut added = false;
    if add_current {
        let overrides: Vec<&str> = version
            .into_iter()
            .flat_map(|version| ["--version", version, "--app-version", version])
            .collect();
        cmd!(
            shell,
            "helm package charts/ksbh --destination {new} {overrides...}"
        )
        .run()?;
        let packaged = shell.read_dir(&new)?;
        let Some(file) = packaged.first().and_then(|path| path.file_name()) else {
            anyhow::bail!("helm package produced no file");
        };
        let target = ::std::path::Path::new(out).join(file);
        if shell.path_exists(&target) {
            println!(
                "{} is already published, keeping it as is",
                target.display()
            );
            shell.copy_file(&published, format!("{out}/index.yaml"))?;
        } else {
            cmd!(
                shell,
                "helm repo index {new} --url {url} --merge {published}"
            )
            .run()?;
            shell.copy_file(new.join(file), &target)?;
            shell.copy_file(new.join("index.yaml"), format!("{out}/index.yaml"))?;
            added = true;
        }
    } else {
        shell.copy_file(&published, format!("{out}/index.yaml"))?;
    }

    shell.copy_file(
        "crates/ksbh-ui/static/css/style.css",
        format!("{out}/css/style.css"),
    )?;
    cmd!(shell, "cp -R docs/static/fonts {out}/fonts").run()?;

    // Helm writes the index newest first.
    let index: serde_json::Value =
        serde_yaml_bw::from_str(&shell.read_file(format!("{out}/index.yaml"))?)?;
    let rows: String = index.pointer("/entries/ksbh")
        .and_then(serde_json::Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|entry| entry.get("version").and_then(serde_json::Value::as_str))
        .map(|version| {
            format!("<tr><td><code>{version}</code></td><td><a href=\"/ksbh-{version}.tgz\">ksbh-{version}.tgz</a></td></tr>")
        })
        .collect();
    let page = include_str!("helm_repo.html")
        .replace("@url@", &url)
        .replace("@rows@", &rows);
    shell.write_file(format!("{out}/index.html"), page)?;
    Ok(added)
}
