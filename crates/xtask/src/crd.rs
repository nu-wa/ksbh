use xshell::{Shell, cmd};

use crate::REPO_ROOT;

const CRD_PATH: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../charts/ksbh/crds/moduleconfigurations.modules.ksbh.rs.yaml"
);

pub fn run() -> anyhow::Result<()> {
    let shell = Shell::new()?;
    shell.change_dir(REPO_ROOT);
    // A separate program, so that xtask itself builds without Pingora and wasmtime.
    let generated = cmd!(shell, "cargo run --package ksbh-core --example crd").read()?;
    // `read` drops the last newline.
    let generated = format!("{generated}\n");
    ::std::fs::write(CRD_PATH, &generated)?;
    println!("wrote {CRD_PATH}");
    Ok(())
}
