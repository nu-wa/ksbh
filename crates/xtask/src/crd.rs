use kube::CustomResourceExt;

const CRD_PATH: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../charts/ksbh/crds/moduleconfigurations.modules.ksbh.rs.yaml"
);

pub fn run(check: bool) -> anyhow::Result<()> {
    let crd = ksbh_core::modules::ModuleConfiguration::crd();
    let generated = serde_yaml_bw::to_string(&crd)?;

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
