use ::std::num::NonZeroU16;

use serde::Deserialize;

#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct PublicEndpointsConfig {
    pub http_port: NonZeroU16,
    pub https_port: NonZeroU16,
}

impl Default for PublicEndpointsConfig {
    fn default() -> Self {
        Self {
            http_port: NonZeroU16::new(80).unwrap(),
            https_port: NonZeroU16::new(443).unwrap(),
        }
    }
}
