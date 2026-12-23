#[derive(Debug, Clone, serde::Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct StaticFileConfig {
    pub path: ::std::path::PathBuf,
    pub list_directory: bool,
}

impl Default for StaticFileConfig {
    fn default() -> Self {
        Self {
            path: ::std::path::PathBuf::from("static"),
            list_directory: false,
        }
    }
}
