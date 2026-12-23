//! Prints the ModuleConfiguration CRD. `cargo xtask crd` writes it into the Helm chart.

use ::std::{error::Error, io::Write};

use kube::CustomResourceExt;

use ksbh_core::modules::ModuleConfiguration;

fn main() -> Result<(), Box<dyn Error>> {
    let crd = serde_yaml_bw::to_string(&ModuleConfiguration::crd())?;
    ::std::io::stdout().write_all(crd.as_bytes())?;
    Ok(())
}
