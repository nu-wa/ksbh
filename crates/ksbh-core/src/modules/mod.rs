use ::std::{collections::HashMap, sync::Arc};

pub mod wasm;

pub type ModuleConfigurationValues = Arc<HashMap<Arc<str>, Arc<str>>>;

pub type ModuleConfigurationType = String;

#[derive(
    serde::Serialize,
    serde::Deserialize,
    kube::CustomResource,
    schemars::JsonSchema,
    Clone,
    Debug,
    PartialEq,
)]
#[kube(
    group = "modules.ksbh.rs",
    version = "v1",
    kind = "ModuleConfiguration",
    shortname = "mc",
    namespaced = false
)]
#[serde(rename_all = "camelCase")]
pub struct ModuleConfigurationSpec {
    #[serde(rename = "type")]
    pub r#type: String,
    pub weight: i32,
    #[schemars(default)]
    pub global: bool,
    /// Runs on every request, and Ingresses cannot exclude it.
    #[serde(default)]
    pub enforced: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub secret_ref: Option<k8s_openapi::api::core::v1::SecretReference>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub config: Option<::std::collections::BTreeMap<String, String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub namespace_selector: Option<k8s_openapi::apimachinery::pkg::apis::meta::v1::LabelSelector>,
    #[serde(default)]
    pub capabilities: Vec<String>,
}

#[cfg(test)]
mod tests {
    use kube::CustomResourceExt;

    use super::ModuleConfiguration;

    #[test]
    fn the_crd_in_the_helm_chart_is_up_to_date() {
        let committed =
            include_str!("../../../../charts/ksbh/crds/moduleconfigurations.modules.ksbh.rs.yaml");
        let generated = serde_yaml_bw::to_string(&ModuleConfiguration::crd()).ok();
        assert!(
            generated.as_deref() == Some(committed),
            "the CRD is out of date; run `cargo xtask crd` and commit the result"
        );
    }
}
