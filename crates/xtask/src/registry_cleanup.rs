use xshell::{Shell, cmd};

/// Deletes the `<version>-beta.*` tags from Docker Hub (the release image) and from Harbor (the
/// docs and charts images). Run after a release is pushed, when the prereleases of it are of no
/// use any more. Docker Hub needs a token that may delete tags.
pub fn run(shell: &Shell, version: &str, dockerhub_repository: &str) -> anyhow::Result<()> {
    let prefix = format!("{version}-beta.");

    let user = shell.var("DOCKERHUB_USERNAME")?;
    let token = shell.var("DOCKERHUB_TOKEN")?;
    let login = serde_json::json!({"username": user, "password": token}).to_string();
    let reply = cmd!(
        shell,
        "curl -fsS -X POST -H Content-Type:application/json --data @- https://hub.docker.com/v2/users/login"
    )
    .stdin(login)
    .read()?;
    let Some(jwt) = serde_json::from_str::<serde_json::Value>(&reply)?
        .get("token")
        .and_then(serde_json::Value::as_str)
        .map(str::to_owned)
    else {
        anyhow::bail!("Docker Hub gave no token for the login");
    };
    let header = format!("Authorization: JWT {jwt}");
    let mut url = format!(
        "https://hub.docker.com/v2/repositories/{dockerhub_repository}/tags?page_size=100&name={prefix}"
    );
    let mut doomed = Vec::new();
    loop {
        let page: serde_json::Value =
            serde_json::from_str(&cmd!(shell, "curl -fsS -H {header} {url}").read()?)?;
        for tag in page
            .get("results")
            .and_then(serde_json::Value::as_array)
            .into_iter()
            .flatten()
        {
            if let Some(name) = tag.get("name").and_then(serde_json::Value::as_str)
                && name.starts_with(&prefix)
            {
                doomed.push(name.to_owned());
            }
        }
        match page.get("next").and_then(serde_json::Value::as_str) {
            Some(next) => url = next.to_owned(),
            None => break,
        }
    }
    for tag in &doomed {
        cmd!(
            shell,
            "curl -fsS -X DELETE -H {header} https://hub.docker.com/v2/repositories/{dockerhub_repository}/tags/{tag}/"
        )
        .quiet()
        .run()?;
        println!("deleted {dockerhub_repository}:{tag}");
    }

    let harbor = shell.var("HARBOR_HOST")?;
    let user = shell.var("HARBOR_USERNAME")?.replace(['\\', '"'], "");
    let password = shell
        .var("HARBOR_PASSWORD")?
        .replace('\\', "\\\\")
        .replace('"', "\\\"");
    // The password goes to curl on its standard input, not in its arguments.
    let credentials = format!("user = \"{user}:{password}\"\n");
    for repository in ["ksbh-docs", "ksbh-charts"] {
        let api = format!("https://{harbor}/api/v2.0/projects/registry/repositories/{repository}");
        let mut doomed = Vec::new();
        for page in 1.. {
            let url = format!("{api}/artifacts?with_tag=true&page_size=100&page={page}");
            let artifacts: serde_json::Value = serde_json::from_str(
                &cmd!(shell, "curl -fsS -K - {url}")
                    .stdin(&credentials)
                    .read()?,
            )?;
            let Some(artifacts) = artifacts.as_array().filter(|list| !list.is_empty()) else {
                break;
            };
            for artifact in artifacts {
                for tag in artifact
                    .get("tags")
                    .and_then(serde_json::Value::as_array)
                    .into_iter()
                    .flatten()
                {
                    if let Some(name) = tag.get("name").and_then(serde_json::Value::as_str)
                        && name.starts_with(&prefix)
                    {
                        doomed.push(name.to_owned());
                    }
                }
            }
        }
        // Deleting the tag, not the artifact: the artifact also carries the commit and time tag
        // that Flux follows.
        for tag in &doomed {
            cmd!(
                shell,
                "curl -fsS -K - -X DELETE {api}/artifacts/{tag}/tags/{tag}"
            )
            .stdin(&credentials)
            .quiet()
            .run()?;
            println!("deleted {harbor}/registry/{repository}:{tag}");
        }
    }
    Ok(())
}
