use ksbh_types::KsbhHashMap;

pub mod chain;
pub mod runtime;

pub type ModuleConfigurationValues =
    crate::KsbhArc<KsbhHashMap<ksbh_types::KsbhStr, ksbh_types::KsbhStr>>;

pub type ModuleConfigurationType = ksbh_types::KsbhHeapStr;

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
    pub name: String,
    #[serde(rename = "type")]
    pub r#type: String,
    pub weight: i32,
    #[schemars(default)]
    pub global: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub secret_ref: Option<k8s_openapi::api::core::v1::SecretReference>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub config: Option<::std::collections::BTreeMap<String, String>>,
    #[serde(default)]
    #[schemars(default)]
    pub requires_body: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub namespace_selector: Option<k8s_openapi::apimachinery::pkg::apis::meta::v1::LabelSelector>,
}
