use sha2::{Digest, Sha256};
use xshell::{Shell, cmd};

use crate::{REPO_ROOT, docs, helm_repo, registry_cleanup};

const DODECA_VERSION: &str = "0.17.0";
/// Of the Linux x86_64 archive of that version.
const DODECA_SHA256: &str = "4c27f9689fe632752d947e1bd4a1cec3cad7a8760fe29e5b1132a4f402f0da24";

/// Builds the docs and the Helm repository, then builds and pushes the release, docs and charts
/// images. Run by CI on `dev`, which publishes `<version>-beta.<time>`, and on `main`, which
/// publishes `<version>` and then deletes the prereleases of it. With `dry_run`, stops short of
/// Docker.
pub fn run(dry_run: bool) -> anyhow::Result<()> {
    let shell = Shell::new()?;
    shell.change_dir(REPO_ROOT);

    let ref_name = shell.var("REF_NAME")?;
    let manifest = shell.read_file("crates/ksbh-bin/Cargo.toml")?;
    let Some(version) = manifest
        .lines()
        .find_map(|line| line.strip_prefix("version = \"")?.strip_suffix('"'))
    else {
        anyhow::bail!("no version in crates/ksbh-bin/Cargo.toml");
    };
    anyhow::ensure!(
        !version.contains('-'),
        "the version in ksbh-bin is {version}: write only the release, like 0.2.0, CI adds -beta.<time> on dev"
    );
    let release = ref_name == "main";
    anyhow::ensure!(
        release || ref_name == "dev",
        "publish runs on dev and main, not on {ref_name}"
    );
    let sha = shell.var("SHA")?;
    let short: String = sha.chars().take(12).collect();
    let stamp = cmd!(shell, "date -u +%Y%m%d%H%M%S").read()?;
    // main publishes the release. dev publishes a prerelease that sorts above the one before it,
    // and the chart's appVersion is that same string, so a chart always starts its own image.
    let published = if release {
        version.to_owned()
    } else {
        format!("{version}-beta.{stamp}")
    };
    // Flux follows the docs and charts images by the commit and time tag.
    let mut tags = vec![published.clone(), format!("{short}-{stamp}")];
    if !release {
        tags.push("latest-dev".to_owned());
    }

    let installed = cmd!(shell, "ddc --version").ignore_status().read();
    if !installed.is_ok_and(|out| out == format!("ddc {DODECA_VERSION}")) {
        let dir = format!("{REPO_ROOT}/.ci-cache/dodeca");
        let url = format!(
            "https://github.com/bearcove/dodeca/releases/download/v{DODECA_VERSION}/dodeca-x86_64-unknown-linux-gnu.tar.xz"
        );
        shell.create_dir(&dir)?;
        cmd!(shell, "curl -fsSL --retry 3 -o {dir}/dodeca.tar.xz {url}").run()?;
        // This job holds the registry passwords, so nothing unexpected may run in it.
        let found = format!(
            "{:x}",
            Sha256::digest(::std::fs::read(format!("{dir}/dodeca.tar.xz"))?)
        );
        anyhow::ensure!(
            found == DODECA_SHA256,
            "the dodeca archive has hash {found}, not {DODECA_SHA256}"
        );
        cmd!(shell, "tar -xJf {dir}/dodeca.tar.xz -C {dir} ./ddc").run()?;
        shell.set_var("PATH", format!("{dir}:{}", shell.var("PATH")?));
    }
    if cmd!(shell, "helm version --short").quiet().read().is_err() {
        let dirs = cmd!(shell, "mise bin-paths helm@4.3.3").read()?;
        let Some(dir) = dirs.lines().next() else {
            anyhow::bail!("helm is not installed and mise could not provide it");
        };
        shell.set_var("PATH", format!("{dir}:{}", shell.var("PATH")?));
    }

    docs::run(&shell, false)?;
    let added = helm_repo::run(&shell, true, Some(&published))?;
    if release && !added {
        println!("{version} is already released: bump the version in ksbh-bin to release again");
        return Ok(());
    }

    let harbor = shell.var("HARBOR_HOST")?;
    let dockerhub = match shell.var("DOCKERHUB_REPOSITORY") {
        Ok(repository) if !repository.is_empty() => repository,
        _ => format!("{}/ksbh", shell.var("DOCKERHUB_USERNAME")?),
    };
    // The beta of `dev` is the same code as the release, but with symbols and the profile pusher, so
    // that a CPU profile names its functions. A release is built without them.
    let beta_build: &[&str] = &[
        "--build-arg",
        "PROFILE=beta",
        "--build-arg",
        "FEATURES=profiling-pyroscope",
    ];
    let images = [
        (
            dockerhub.clone(),
            "docker/build/release.Dockerfile",
            if release { &[] } else { beta_build },
        ),
        (
            format!("{harbor}/registry/ksbh-docs"),
            "docker/build/docs-site.Dockerfile",
            &[],
        ),
        (
            format!("{harbor}/registry/ksbh-charts"),
            "docker/build/charts-site.Dockerfile",
            &[],
        ),
    ];
    if dry_run {
        for (repository, dockerfile, build_args) in &images {
            println!(
                "would push {repository} with tags {tags:?} from {dockerfile} {}",
                build_args.join(" ")
            );
        }
        return Ok(());
    }

    // The runner may mount its Docker config read-only, and `docker login` writes to it.
    let docker_config = shell.create_temp_dir()?;
    let mounted = shell
        .var("DOCKER_CONFIG")
        .unwrap_or_else(|_| "/root/.docker".to_owned());
    let mounted = format!("{mounted}/config.json");
    if shell.path_exists(&mounted) {
        shell.copy_file(&mounted, docker_config.path().join("config.json"))?;
    }
    shell.set_var("DOCKER_CONFIG", docker_config.path());
    for (registry, user, password) in [
        (harbor.as_str(), "HARBOR_USERNAME", "HARBOR_PASSWORD"),
        ("docker.io", "DOCKERHUB_USERNAME", "DOCKERHUB_TOKEN"),
    ] {
        let user = shell.var(user)?;
        let password = shell.var(password)?;
        cmd!(
            shell,
            "docker login {registry} --username {user} --password-stdin"
        )
        .stdin(password)
        .run()?;
    }

    for (repository, dockerfile, build_args) in &images {
        let mut args: Vec<String> = build_args.iter().map(ToString::to_string).collect();
        for tag in &tags {
            args.push("--tag".to_owned());
            args.push(format!("{repository}:{tag}"));
        }
        cmd!(
            shell,
            "docker buildx build --push --file {dockerfile} {args...} ."
        )
        .run()?;
    }

    if release {
        registry_cleanup::run(&shell, version, &dockerhub)?;
    }
    Ok(())
}
