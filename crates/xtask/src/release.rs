use xshell::{Shell, cmd};

use crate::REPO_ROOT;

/// Sets the version of ksbh and its chart and regenerates CHANGELOG.md. Runs no git writes.
pub fn run(version: &str) -> anyhow::Result<()> {
    let core = version.split_once('-').map_or(version, |(core, _)| core);
    let numbers: Vec<_> = core.split('.').collect();
    anyhow::ensure!(
        numbers.len() == 3
            && numbers.iter().all(|part| part.parse::<u64>().is_ok())
            && version
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b".-".contains(&byte)),
        "`{version}` is not a version like 0.2.0 or 0.2.0-beta.2 (no leading v)"
    );

    let shell = Shell::new()?;
    shell.change_dir(REPO_ROOT);
    let tag = format!("v{version}");
    let existing = cmd!(shell, "git tag --list {tag}").read()?;
    anyhow::ensure!(existing.is_empty(), "tag {tag} already exists");

    // Every file is read and checked before the first one is written.
    let mut writes = Vec::new();
    for (path, fields) in [
        (
            "crates/ksbh-bin/Cargo.toml",
            vec![("version = ", format!("version = \"{version}\""))],
        ),
        (
            "charts/ksbh/Chart.yaml",
            vec![
                ("version: ", format!("version: {version}")),
                ("appVersion: ", format!("appVersion: \"{version}\"")),
            ],
        ),
    ] {
        let mut lines: Vec<String> = shell.read_file(path)?.lines().map(str::to_owned).collect();
        for (prefix, replacement) in fields {
            let Some(line) = lines.iter_mut().find(|line| line.starts_with(prefix)) else {
                anyhow::bail!("no `{prefix}` line in {path}");
            };
            *line = replacement;
        }
        writes.push((path, lines.join("\n") + "\n"));
    }
    for (path, contents) in writes {
        shell.write_file(path, contents)?;
    }

    cmd!(shell, "cargo update --workspace --offline").run()?;
    cmd!(shell, "git-cliff --tag {tag} --output CHANGELOG.md").run()?;

    println!("\nReview the diff, then:");
    println!("  git add Cargo.lock CHANGELOG.md charts/ksbh/Chart.yaml crates/ksbh-bin/Cargo.toml");
    println!("  git commit -m 'release: {tag}'");
    println!("  git tag {tag}");
    println!("  git push origin HEAD {tag}");
    Ok(())
}
