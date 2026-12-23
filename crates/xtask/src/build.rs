use anyhow::Context as _;
use xshell::{Shell, cmd};

pub fn run(release: bool) -> anyhow::Result<()> {
    let shell = Shell::new()?;
    let profile: &[&str] = if release { &["--release"] } else { &[] };
    cmd!(shell, "cargo build {profile...}").run()?;
    Ok(())
}

/// Builds the KSBH binary that e2e tests and drills run, and returns its path. CI tests the
/// release build. Locally the `fast` profile is used, which rebuilds in seconds. With
/// `KSBH_BINARY` set, that binary is used and nothing is built.
pub fn test_binary() -> anyhow::Result<::std::path::PathBuf> {
    if let Some(binary) = ::std::env::var_os("KSBH_BINARY") {
        let binary = ::std::path::Path::new(crate::REPO_ROOT).join(binary);
        return binary
            .canonicalize()
            .with_context(|| format!("KSBH_BINARY: {}", binary.display()));
    }
    let profile = match ::std::env::var_os("CI") {
        Some(_) => "release",
        None => "fast",
    };
    let shell = Shell::new()?;
    shell.change_dir(crate::REPO_ROOT);
    cmd!(shell, "cargo build --profile {profile} -p ksbh").run()?;

    Ok(::std::path::Path::new(crate::REPO_ROOT)
        .join("target")
        .join(profile)
        .join("ksbh"))
}
