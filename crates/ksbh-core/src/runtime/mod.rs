mod id;
mod snapshot;
mod state;
mod update;

pub use id::SourceId;
pub use snapshot::RuntimeSnapshot;
pub use state::RuntimeState;
pub use update::{FallbackDefinition, RuntimeUpdate, SourceDefinition};

pub type Snapshot = ::std::sync::Arc<arc_swap::ArcSwap<RuntimeSnapshot>>;
