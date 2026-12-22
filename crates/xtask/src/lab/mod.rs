//! A local Kubernetes cluster running real applications behind KSBH.
//!
//! Every check has one right answer, most of them "the same as asking the application directly".
//! The cluster stays up between runs; `lab down` deletes it.

mod checks;
mod cluster;
mod http;

use ::std::{path::PathBuf, time::Instant};

use xshell::Shell;

use crate::REPO_ROOT;

const CLUSTER: &str = "ksbh-lab";
const HTTPS_PORT: u16 = 18443;

pub struct Check {
    name: &'static str,
    run: fn(&Lab) -> anyhow::Result<()>,
    /// A KSBH bug this check has found and that is not fixed yet. It is reported, and does not
    /// fail the run.
    known: Option<&'static str>,
}

pub struct Lab {
    shell: Shell,
    dir: PathBuf,
}

pub fn run(action: &str, filter: Option<&str>) -> anyhow::Result<()> {
    let dir = PathBuf::from(REPO_ROOT).join("target/lab");
    ::std::fs::create_dir_all(dir.join("tmp"))?;
    let shell = Shell::new()?;
    shell.change_dir(REPO_ROOT);
    // Keeps every kubectl and helm call away from the cluster in the user's own kubeconfig.
    shell.set_var("KUBECONFIG", dir.join("kubeconfig"));
    let lab = Lab { shell, dir };

    match action {
        "up" => lab.up(),
        "down" => lab.down(),
        "test" => {
            let mut ran = 0;
            let mut known = 0;
            let mut failed = Vec::new();
            for check in checks::all() {
                if filter.is_some_and(|filter| !check.name.contains(filter)) {
                    continue;
                }
                ran += 1;
                let started = Instant::now();
                let result = (check.run)(&lab);
                let seconds = started.elapsed().as_secs();
                match (result, check.known) {
                    (Ok(()), None) => println!("  pass   {} ({seconds}s)", check.name),
                    (Ok(()), Some(_)) => {
                        println!("  FIXED  {} passes but is marked as known", check.name);
                        failed.push(check.name);
                    }
                    (Err(error), Some(reason)) => {
                        known += 1;
                        println!("  known  {}: {reason}\n         {error:#}", check.name);
                    }
                    (Err(error), None) => {
                        println!("  FAIL   {} ({seconds}s)\n         {error:#}", check.name);
                        failed.push(check.name);
                    }
                }
            }
            anyhow::ensure!(ran > 0, "no lab check matches");
            println!(
                "\n{ran} checks, {known} known bugs, {} failed",
                failed.len()
            );
            anyhow::ensure!(failed.is_empty(), "failed: {}", failed.join(", "));
            Ok(())
        }
        other => anyhow::bail!("unknown action '{other}', expected up, test or down"),
    }
}
