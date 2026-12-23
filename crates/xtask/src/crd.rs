use xshell::{Shell, cmd};

use crate::REPO_ROOT;

const CRD_PATH: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../charts/ksbh/crds/moduleconfigurations.modules.ksbh.rs.yaml"
);

pub fn run(check: bool) -> anyhow::Result<()> {
    let shell = Shell::new()?;
    shell.change_dir(REPO_ROOT);
    // A separate program, so that xtask itself builds without Pingora and wasmtime.
    let generated = cmd!(shell, "cargo run --package ksbh-core --example crd").read()?;
    // `read` drops the last newline.
    let generated = format!("{generated}\n");

    if check {
        let committed = ::std::fs::read_to_string(CRD_PATH)?;
        anyhow::ensure!(
            committed == generated,
            "{CRD_PATH} is out of date; run `cargo xtask crd` and commit the result"
        );
        println!("{CRD_PATH} is up to date");
    } else {
        ::std::fs::write(CRD_PATH, &generated)?;
        println!("wrote {CRD_PATH}");
    }
    Ok(())
}
