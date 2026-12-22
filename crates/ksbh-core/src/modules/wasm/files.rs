//! The files modules with the `files` capability may read: the ones in a folder of their own,
//! `<modules.data_directory>/<module name>/`.
//!
//! A module never gets a path or a handle. KSBH reads the file, and keeps it in memory only while
//! modules keep asking for it: a file nobody read for `cache_idle` is dropped, and all of them
//! together stay within `cache_bytes`. A file is checked for changes at most once per `recheck`.

use ::std::{
    collections::HashMap,
    io::Read,
    net::IpAddr,
    os::unix::fs::DirBuilderExt,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{Instant, SystemTime},
};

use crate::configuration::ModuleFilesConfig;

mod cidr;
#[cfg(test)]
mod tests;
mod write;
#[cfg(test)]
mod write_tests;

pub use cidr::CidrSet;

/// How many names `list` returns.
const MAX_LISTED: usize = 1000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum FileError {
    #[error("no such file")]
    NotFound,
    #[error("the file is larger than the limit")]
    TooLarge,
    #[error("not a file name KSBH accepts, or a symlink")]
    InvalidName,
    #[error("the file is not what was asked of it")]
    InvalidFormat,
    #[error("the folder has no room for the file")]
    Full,
    #[error("the file could not be read")]
    HostFailure,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Kind {
    Raw,
    Networks,
    Pairs,
}

#[derive(Clone)]
enum Parsed {
    Raw(Arc<Vec<u8>>),
    Networks(Arc<CidrSet>),
    Pairs(Arc<HashMap<String, String>>),
}

enum Fetched {
    Unchanged,
    Data {
        bytes: Vec<u8>,
        modified: SystemTime,
        length: u64,
    },
}

struct Entry {
    parsed: Parsed,
    bytes: usize,
    modified: SystemTime,
    length: u64,
    checked: Instant,
    used: Instant,
}

pub struct FileStore {
    root: PathBuf,
    config: ModuleFilesConfig,
    /// Module name, file name and how it was parsed.
    entries: Mutex<HashMap<(String, String, Kind), Entry>>,
    /// Held while a module writes, so two writes cannot both fit in the last of a quota.
    writing: Arc<Mutex<()>>,
}

/// A module or file name KSBH accepts: letters, digits, `.`, `_` and `-`, not starting with a dot.
fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 128
        && !name.starts_with('.')
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-'))
}

/// Opens the module's folder, creating it when it does not exist. Everything after this is
/// resolved inside the folder, which keeps a file from pointing out of it.
pub(super) fn open_folder(root: &Path, module: &str) -> Result<cap_std::fs::Dir, FileError> {
    let folder = root.join(module);
    ::std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&folder)
        .map_err(|_error| FileError::HostFailure)?;
    cap_std::fs::Dir::open_ambient_dir(&folder, cap_std::ambient_authority())
        .map_err(|_error| FileError::HostFailure)
}

/// Reads one file of the module's folder, unless it is the one described by `known`.
fn fetch(
    root: &Path,
    module: &str,
    name: &str,
    max: usize,
    known: Option<(SystemTime, u64)>,
) -> Result<Fetched, FileError> {
    let folder = open_folder(root, module)?;
    let io_error = |error: ::std::io::Error| match error.kind() {
        ::std::io::ErrorKind::NotFound => FileError::NotFound,
        _ => FileError::HostFailure,
    };

    // A symlink could point anywhere the operator can read, so none is followed.
    let linked = folder.symlink_metadata(name).map_err(io_error)?;
    if !linked.is_file() {
        return Err(FileError::InvalidName);
    }
    let file = folder.open(name).map_err(io_error)?;
    let metadata = file.metadata().map_err(io_error)?;
    let modified = metadata.modified().map_err(io_error)?.into_std();
    let length = metadata.len();
    if usize::try_from(length).map_or(true, |length| length > max) {
        return Err(FileError::TooLarge);
    }
    if known == Some((modified, length)) {
        return Ok(Fetched::Unchanged);
    }

    let mut bytes = Vec::new();
    file.take(max as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(io_error)?;
    if bytes.len() > max {
        return Err(FileError::TooLarge);
    }
    Ok(Fetched::Data {
        bytes,
        modified,
        length,
    })
}

fn parse(kind: Kind, bytes: Vec<u8>) -> Result<Parsed, FileError> {
    if kind == Kind::Raw {
        return Ok(Parsed::Raw(Arc::new(bytes)));
    }
    let text = String::from_utf8(bytes).map_err(|_error| FileError::InvalidFormat)?;
    if kind == Kind::Networks {
        let set = CidrSet::parse(&text).ok_or(FileError::InvalidFormat)?;
        return Ok(Parsed::Networks(Arc::new(set)));
    }
    let mut pairs = HashMap::new();
    for line in text.lines().map(str::trim) {
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let (key, value) = line.split_once(char::is_whitespace).unwrap_or((line, ""));
        pairs
            .entry(key.to_string())
            .or_insert(value.trim().to_string());
    }
    Ok(Parsed::Pairs(Arc::new(pairs)))
}

impl FileStore {
    pub fn new(root: PathBuf, config: ModuleFilesConfig) -> Self {
        Self {
            root,
            config,
            entries: Mutex::new(HashMap::new()),
            writing: Arc::new(Mutex::new(())),
        }
    }

    pub async fn read(&self, module: &str, name: &str) -> Result<Arc<Vec<u8>>, FileError> {
        match self.load(module, name, Kind::Raw).await? {
            Parsed::Raw(bytes) => Ok(bytes),
            _ => Err(FileError::HostFailure),
        }
    }

    /// The label of the longest network in the file that holds `address`.
    pub async fn match_ip(
        &self,
        module: &str,
        name: &str,
        address: IpAddr,
    ) -> Result<Option<String>, FileError> {
        match self.load(module, name, Kind::Networks).await? {
            Parsed::Networks(set) => Ok(set.find(address).map(str::to_string)),
            _ => Err(FileError::HostFailure),
        }
    }

    pub async fn get(
        &self,
        module: &str,
        name: &str,
        key: &str,
    ) -> Result<Option<String>, FileError> {
        match self.load(module, name, Kind::Pairs).await? {
            Parsed::Pairs(pairs) => Ok(pairs.get(key).cloned()),
            _ => Err(FileError::HostFailure),
        }
    }

    /// The names of the files in the module's folder, sorted.
    pub async fn list(&self, module: &str) -> Result<Vec<String>, FileError> {
        if !valid_name(module) {
            return Err(FileError::InvalidName);
        }
        let root = self.root.clone();
        let module = module.to_string();
        tokio::task::spawn_blocking(move || {
            let folder = open_folder(&root, &module)?;
            let entries = folder.entries().map_err(|_error| FileError::HostFailure)?;
            let mut names: Vec<String> = entries
                .flatten()
                .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_file()))
                .filter_map(|entry| entry.file_name().into_string().ok())
                .filter(|name| valid_name(name))
                .collect();
            names.sort();
            names.truncate(MAX_LISTED);
            Ok(names)
        })
        .await
        .map_err(|_error| FileError::HostFailure)?
    }

    /// Drops what nobody read for `cache_idle`. Called about once a second.
    pub fn expire(&self) {
        if let Ok(mut entries) = self.entries.lock() {
            let idle = self.config.cache_idle;
            entries.retain(|_key, entry| entry.used.elapsed() < idle);
        }
    }

    async fn load(&self, module: &str, name: &str, kind: Kind) -> Result<Parsed, FileError> {
        if !valid_name(module) || !valid_name(name) {
            return Err(FileError::InvalidName);
        }
        let key = (module.to_string(), name.to_string(), kind);

        let mut known = {
            let mut entries = self
                .entries
                .lock()
                .map_err(|_error| FileError::HostFailure)?;
            match entries.get_mut(&key) {
                Some(entry) => {
                    entry.used = Instant::now();
                    if entry.checked.elapsed() < self.config.recheck {
                        return Ok(entry.parsed.clone());
                    }
                    Some((entry.modified, entry.length))
                }
                None => None,
            }
        };

        loop {
            let (root, module, name) = (self.root.clone(), key.0.clone(), key.1.clone());
            let max = self.config.max_file_bytes.get();
            let fetched =
                tokio::task::spawn_blocking(move || fetch(&root, &module, &name, max, known))
                    .await
                    .map_err(|_error| FileError::HostFailure)??;

            let (bytes, modified, length) = match fetched {
                Fetched::Data {
                    bytes,
                    modified,
                    length,
                } => (bytes, modified, length),
                Fetched::Unchanged => {
                    // The entry can have been evicted while the file was checked.
                    match self.touch(&key, None) {
                        Some(parsed) => return Ok(parsed),
                        None => {
                            known = None;
                            continue;
                        }
                    }
                }
            };

            let size = bytes.len();
            return match parse(kind, bytes) {
                Ok(parsed) => {
                    self.insert(key, parsed.clone(), size, modified, length);
                    Ok(parsed)
                }
                Err(error) => {
                    tracing::warn!(
                        module = key.0,
                        file = key.1,
                        "file is not valid, keeping what was read before"
                    );
                    self.touch(&key, Some((modified, length))).ok_or(error)
                }
            };
        }
    }

    /// Marks the entry as just checked, for a file that is the one in memory or that cannot be
    /// parsed. `changed` is a file that cannot be parsed, so it is not read again until it changes.
    fn touch(
        &self,
        key: &(String, String, Kind),
        changed: Option<(SystemTime, u64)>,
    ) -> Option<Parsed> {
        let mut entries = self.entries.lock().ok()?;
        let entry = entries.get_mut(key)?;
        entry.checked = Instant::now();
        if let Some((modified, length)) = changed {
            entry.modified = modified;
            entry.length = length;
        }
        Some(entry.parsed.clone())
    }

    /// Keeps `parsed` unless it alone is more than the budget, making room by dropping the least
    /// recently used entries first.
    fn insert(
        &self,
        key: (String, String, Kind),
        parsed: Parsed,
        bytes: usize,
        modified: SystemTime,
        length: u64,
    ) {
        let budget = self.config.cache_bytes.get();
        let Ok(mut entries) = self.entries.lock() else {
            return;
        };
        entries.remove(&key);
        if bytes > budget {
            return;
        }
        let mut total: usize = entries.values().map(|entry| entry.bytes).sum();
        while total + bytes > budget {
            let Some(oldest) = entries
                .iter()
                .min_by_key(|(_key, entry)| entry.used)
                .map(|(key, _entry)| key.clone())
            else {
                break;
            };
            if let Some(removed) = entries.remove(&oldest) {
                total -= removed.bytes;
            }
        }
        let now = Instant::now();
        entries.insert(
            key,
            Entry {
                parsed,
                bytes,
                modified,
                length,
                checked: now,
                used: now,
            },
        );
    }
}
