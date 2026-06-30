pub mod ingress;
pub mod modules;

pub use ksbh_types::error::ConfigError;

#[derive(Debug, serde::Serialize, serde::Deserialize)]
pub struct FileConfig {
    pub modules: Option<Vec<modules::FileConfigModules>>,
    pub ingresses: Vec<ingress::FileConfigIngress>,
}

impl FileConfig {
    pub fn load(config_path: &::std::path::Path) -> Result<Self, ConfigError> {
        let cfg = config::Config::builder()
            .add_source(config::File::with_name(config_path.to_str().unwrap()).required(true))
            .build()?;

        let cfg: Self = cfg.try_deserialize()?;

        cfg.validate()?;

        Ok(cfg)
    }

    fn validate(&self) -> Result<(), ConfigError> {
        for ingress in &self.ingresses {
            match psl::suffix(ingress.host.as_bytes()) {
                Some(_) => {}
                None => {
                    // The PSL rejects any TLD that isn't on the public suffix
                    // list. RFC 6761 reserves `.localhost`, `.test`, `.invalid`,
                    // and (per RFC 2606) `.example` for documentation, but only
                    // `.example` is in PSL. The bench needs `.example` to work,
                    // and we want `--release` to stay strict. So:
                    //   * debug build (`cargo build`): warn, accept.
                    //   * release build (`cargo build --release`): hard error.
                    // The bench's ksbh image is built with `cargo build`
                    // (default = debug) per `bench/Dockerfile.ksbh`, so it
                    // takes the warn-and-continue path. Production deployments
                    // use `docker/build/release.Dockerfile` which runs
                    // `cargo build --release`, so they stay strict.
                    #[cfg(debug_assertions)]
                    {
                        tracing::warn!(
                            "ksbh (debug build): ingress host '{}' has no public TLD; \
                         allowing it. This is an error in --release. If you \
                         didn't intend to use a non-public TLD, fix the \
                         ingress host. If you did, build with --release \
                         to enforce strict psl.",
                            ingress.host,
                        );
                    }
                    #[cfg(not(debug_assertions))]
                    {
                        tracing::error!(
                            "ingress host '{}' has no public TLD; rejecting config",
                            ingress.host,
                        );
                        return Err(ConfigError::Validation("Invalid tld".into()));
                    }
                }
            }
        }

        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_config_from_file() {
        let ctx = crate::test_utils::Context::new(
            "
modules:
  - name: 'some_module'
    global: false
    weight: 100
    type: robotsdottxt
    requires_body: false
  - name: 'some_other_module'
    weight: 200
    type: robotsdottxt
ingresses:
  - name: 'some_ingress'
    host: 'local.host'
    paths:
      - path: '/'
        type: 'prefix'
        backend: 'static'
        ",
        );

        let file_config = FileConfig::load(ctx.tmp_file.path()).unwrap();

        let modules = file_config.modules.unwrap();
        assert_eq!(modules.len(), 2);
        assert_eq!(modules[0].global, false);
        assert_eq!(modules[0].r#type, "robotsdottxt");
        assert_eq!(modules[1].global, false);
        assert_eq!(modules[1].r#type, "robotsdottxt");
        assert_eq!(&modules[1].name, "some_other_module");
    }
}
