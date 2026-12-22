use ksbh_core::error::ConfigError;

use ksbh_core::routing::{ModuleConfig, ModuleDefinition};

#[derive(Debug, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FileConfigModule {
    pub name: String,
    #[serde(rename = "type")]
    pub mod_type: String,
    pub weight: i32,
    #[serde(default)]
    pub global: bool,
    #[serde(default)]
    pub enforced: bool,
    #[serde(default)]
    pub capabilities: Vec<String>,
    #[serde(default)]
    pub config: ::std::collections::BTreeMap<String, FileConfigValue>,
    #[serde(default)]
    pub failure_policy: Option<ksbh_core::configuration::ModuleFailurePolicy>,
}

#[derive(Debug)]
pub enum FileConfigValue {
    Literal(String),
    Environment(String),
    File(::std::path::PathBuf),
}

/// By hand, because the derived errors quote what was written, which may be a secret.
impl<'de> serde::Deserialize<'de> for FileConfigValue {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let expected = || {
            serde::de::Error::custom(
                "a module configuration value is one of `literal:`, `environment:` or `file:`, \
                 followed by text",
            )
        };
        let table = config::Value::deserialize(deserializer)?
            .into_table()
            .map_err(|_error| expected())?;
        let mut entries = table.into_iter();
        let (Some((kind, value)), None) = (entries.next(), entries.next()) else {
            return Err(expected());
        };
        let text = value.into_string().map_err(|_error| expected())?;
        match kind.as_str() {
            "literal" => Ok(Self::Literal(text)),
            "environment" => Ok(Self::Environment(text)),
            "file" => Ok(Self::File(text.into())),
            _ => Err(expected()),
        }
    }
}

impl FileConfigModule {
    pub fn into_definition(
        self,
        config_directory: &::std::path::Path,
    ) -> Result<ksbh_core::routing::ModuleDefinition, ksbh_core::error::ConfigError> {
        let mut configuration = Vec::with_capacity(self.config.len());

        for (name, source) in self.config {
            let value = match source {
                FileConfigValue::Literal(value) => value,
                FileConfigValue::Environment(value) => ::std::env::var(&value).map_err(|error| ConfigError::Validation(format!(
                            "module '{}' configuration '{}': cannot read environment variable '{}': {}",
                            self.name, name, value, error
                        )))?,
                FileConfigValue::File(path) => {
                    let path = if path.is_absolute() {
                        path
                    } else {
                        config_directory.join(path)
                    };

                    ::std::fs::read_to_string(&path).map_err(|error| ConfigError::Validation(format!(
                            "module '{}' configuration '{}': cannot read '{}': {}",
                            self.name,
                            name,
                            path.display(),
                            error
                        )))?
                }
            };

            configuration.push(ModuleConfig { name, value });
        }

        let capabilities = ksbh_core::routing::modules::parse_capabilities(&self.capabilities)
            .map_err(|capability| {
                ConfigError::Validation(format!(
                    "module '{}' declares unknown capability '{}'",
                    self.name, capability
                ))
            })?;

        Ok(ModuleDefinition {
            name: self.name,
            mod_type: self.mod_type,
            weight: self.weight,
            global: self.global || self.enforced,
            enforced: self.enforced,
            configuration,
            capabilities,
            failure_policy: self.failure_policy,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The error is logged, and what was mistyped is often the secret itself.
    #[test]
    fn a_mistyped_value_is_not_repeated_in_the_error() {
        for value in [
            "hunter2",
            "{ hunter2: x }",
            "{ literal: [hunter2] }",
            "[hunter2]",
        ] {
            let text = format!("name: a\ntype: b\nweight: 1\nconfig:\n  secret: {value}\n");
            let parsed = config::Config::builder()
                .add_source(config::File::from_str(&text, config::FileFormat::Yaml))
                .build()
                .and_then(|built| built.try_deserialize::<FileConfigModule>());
            let error = parsed.err().map(|error| error.to_string());
            assert!(
                error
                    .as_ref()
                    .is_some_and(|error| !error.contains("hunter2")),
                "{value}: {error:?}"
            );
        }
    }
}
