//! Checks that `vendor/` is Pingora from crates.io plus the patches in `vendor/patches`, and
//! nothing else, so nobody edits the copy by hand.

use ::std::path::Path;

use sha2::{Digest, Sha256};
use xshell::{Shell, cmd};

use crate::REPO_ROOT;

const VERSION: &str = "0.9.1";

/// Crate name and the SHA-256 of its `.crate` file, as in the `Cargo.lock` before we patched it.
const CRATES: [(&str, &str); 2] = [
    (
        "pingora-core",
        "a535f47f65fdcb003f9e1df04cd18e614c128dfe9388acce3f211ae38ac14d68",
    ),
    (
        "pingora-proxy",
        "8e3d5670490740405ecc8c6f75c3fcbce4d24f7adaffb355ca44550e7918e358",
    ),
];

pub fn run() -> anyhow::Result<()> {
    let repo = Path::new(REPO_ROOT).canonicalize()?;
    // Downloads stay between runs. The tree is rebuilt every time.
    let downloads = repo.join("target/pingora-check");
    let tree = downloads.join("tree");
    if tree.exists() {
        ::std::fs::remove_dir_all(&tree)?;
    }
    ::std::fs::create_dir_all(&tree)?;
    let shell = Shell::new()?;
    shell.change_dir(&tree);

    for (name, sha256) in CRATES {
        let archive = downloads.join(format!("{name}-{VERSION}.crate"));
        if !archive.exists() {
            let url = format!("https://static.crates.io/crates/{name}/{name}-{VERSION}.crate");
            cmd!(shell, "curl -fsSL -o {archive} {url}").run()?;
        }
        let found = format!("{:x}", Sha256::digest(::std::fs::read(&archive)?));
        anyhow::ensure!(
            found == sha256,
            "{} has hash {found}, not {sha256}; delete it to download again",
            archive.display()
        );
        cmd!(shell, "tar -xzf {archive}").run()?;
        ::std::fs::rename(tree.join(format!("{name}-{VERSION}")), tree.join(name))?;
    }

    let mut patches: Vec<_> = ::std::fs::read_dir(repo.join("vendor/patches"))?
        .collect::<Result<Vec<_>, _>>()?
        .into_iter()
        .map(|entry| entry.path())
        .collect();
    patches.sort();
    for patch in &patches {
        cmd!(shell, "git apply -p1 {patch}").run()?;
    }

    for (name, _) in CRATES {
        let ours = repo.join("vendor").join(name);
        let rebuilt = tree.join(name);
        anyhow::ensure!(
            cmd!(shell, "diff -r {rebuilt} {ours}")
                .quiet()
                .run()
                .is_ok(),
            "vendor/{name} differs from {name} {VERSION} plus vendor/patches; \
             run `diff -r target/pingora-check/tree/{name} vendor/{name}` to see how"
        );
    }
    println!(
        "vendor/ is Pingora {VERSION} plus {} patches",
        patches.len()
    );
    Ok(())
}
