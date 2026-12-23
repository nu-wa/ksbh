use ::std::num::NonZeroU32;

#[derive(Debug, Clone, Default, serde::Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ObservabilityConfig {
    pub pyroscope: Option<PyroscopeConfig>,
}

#[derive(Debug, Clone, serde::Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct PyroscopeConfig {
    pub endpoint: String,
    pub sample_rate: NonZeroU32,
}

impl Default for PyroscopeConfig {
    fn default() -> Self {
        Self {
            endpoint: String::new(),
            sample_rate: NonZeroU32::MIN.saturating_add(99),
        }
    }
}
