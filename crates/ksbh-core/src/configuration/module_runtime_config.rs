use ::std::{num::NonZeroUsize, path::PathBuf, time::Duration};

use serde::Deserialize;

/// What modules with the `files` capability may read, and how long KSBH keeps it in memory.
#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ModuleFilesConfig {
    /// Largest file, in bytes, that a module may read.
    pub max_file_bytes: NonZeroUsize,
    /// Most bytes of files kept in memory, over all modules. The least recently used go first.
    pub cache_bytes: NonZeroUsize,
    /// A file nobody read for this long is dropped from memory.
    #[serde(with = "humantime_serde")]
    pub cache_idle: Duration,
    /// How often a file that is in memory is checked for changes.
    #[serde(with = "humantime_serde")]
    pub recheck: Duration,
    /// Most bytes one module's folder may hold, counting what a module with `files-write` adds.
    pub max_folder_bytes: NonZeroUsize,
}

/// What modules with the `database` and `database-write` capabilities may do with their own
/// Postgres schema.
#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ModuleDatabaseConfig {
    /// A statement that leaves the module's schema larger than this, and grew it, is undone.
    pub max_bytes: NonZeroUsize,
    /// Most rows one query may return.
    pub max_rows: NonZeroUsize,
    /// Most bytes of values one query may return.
    pub max_result_bytes: NonZeroUsize,
    /// A statement running longer than this is stopped.
    #[serde(with = "humantime_serde")]
    pub timeout: Duration,
    /// A connection nobody used for this long is closed.
    #[serde(with = "humantime_serde")]
    pub idle: Duration,
    /// Most connections this KSBH keeps open for module databases, over all modules. It is also
    /// the most statements running at once.
    pub max_connections: NonZeroUsize,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ModuleRuntimeConfig {
    /// Path prefix for module callbacks. A callback is `{callback_path}{module-name}/callback`.
    pub callback_path: String,
    pub modules_directory: PathBuf,
    /// Where each module gets a folder of its own, named after the module, for the files it may
    /// read. KSBH creates the folders.
    pub data_directory: PathBuf,
    pub files: ModuleFilesConfig,
    pub database: ModuleDatabaseConfig,
}

impl Default for ModuleFilesConfig {
    fn default() -> Self {
        Self {
            max_file_bytes: NonZeroUsize::MIN.saturating_add(8 * 1024 * 1024 - 1),
            cache_bytes: NonZeroUsize::MIN.saturating_add(64 * 1024 * 1024 - 1),
            cache_idle: Duration::from_secs(60),
            recheck: Duration::from_secs(5),
            max_folder_bytes: NonZeroUsize::MIN.saturating_add(64 * 1024 * 1024 - 1),
        }
    }
}

impl Default for ModuleDatabaseConfig {
    fn default() -> Self {
        Self {
            max_bytes: NonZeroUsize::MIN.saturating_add(64 * 1024 * 1024 - 1),
            max_rows: NonZeroUsize::MIN.saturating_add(9_999),
            max_result_bytes: NonZeroUsize::MIN.saturating_add(8 * 1024 * 1024 - 1),
            timeout: Duration::from_secs(1),
            idle: Duration::from_secs(60),
            max_connections: NonZeroUsize::MIN.saturating_add(9),
        }
    }
}

impl Default for ModuleRuntimeConfig {
    fn default() -> Self {
        Self {
            callback_path: "/_ksbh/modules/".into(),
            modules_directory: "/app/modules".into(),
            data_directory: "/app/data/modules".into(),
            files: ModuleFilesConfig::default(),
            database: ModuleDatabaseConfig::default(),
        }
    }
}
