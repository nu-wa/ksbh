use ::std::num::NonZeroUsize;

use serde::Deserialize;

#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct WasmConfig {
    pub memory_size: NonZeroUsize,
    pub table_size: NonZeroUsize,
}

#[derive(Clone)]
pub struct ResolvedWasmConfig {
    pub memory_size: usize,
    pub table_size: usize,
}

impl Default for WasmConfig {
    fn default() -> Self {
        Self {
            memory_size: NonZeroUsize::new(1024 * 8).unwrap(),
            table_size: NonZeroUsize::new(12).unwrap(),
        }
    }
}
