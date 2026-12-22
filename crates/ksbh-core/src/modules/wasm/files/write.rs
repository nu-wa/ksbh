//! Changes to the files of a module's folder, for modules with `files-write`.

use ::std::{
    io::Write,
    sync::atomic::{AtomicU64, Ordering},
};

use super::{FileError, FileStore, MAX_LISTED, open_folder, valid_name};

static NEXT_TEMPORARY: AtomicU64 = AtomicU64::new(0);

impl FileStore {
    /// Replaces the file in one step: a reader sees the old file or the new one, never half.
    pub async fn write(&self, module: &str, name: &str, bytes: Vec<u8>) -> Result<(), FileError> {
        if !valid_name(module) || !valid_name(name) {
            return Err(FileError::InvalidName);
        }
        if bytes.len() > self.config.max_file_bytes.get() {
            return Err(FileError::TooLarge);
        }
        let (root, writing) = (self.root.clone(), self.writing.clone());
        let (module_owned, name_owned) = (module.to_string(), name.to_string());
        let quota = self.config.max_folder_bytes.get() as u64;

        tokio::task::spawn_blocking(move || {
            let _guard = writing.lock().map_err(|_error| FileError::HostFailure)?;
            let folder = open_folder(&root, &module_owned)?;

            let mut used = 0u64;
            let mut files = 0usize;
            for entry in folder
                .entries()
                .map_err(|_error| FileError::HostFailure)?
                .flatten()
            {
                if entry.file_name().to_str() == Some(name_owned.as_str()) {
                    if !entry.file_type().is_ok_and(|kind| kind.is_file()) {
                        return Err(FileError::InvalidName);
                    }
                    continue;
                }
                files += 1;
                used += entry.metadata().map_or(0, |metadata| metadata.len());
            }
            if used + bytes.len() as u64 > quota || files >= MAX_LISTED {
                return Err(FileError::Full);
            }

            let temporary = format!(
                ".tmp-{}-{}",
                ::std::process::id(),
                NEXT_TEMPORARY.fetch_add(1, Ordering::Relaxed)
            );
            let mut options = cap_std::fs::OpenOptions::new();
            options.write(true).create_new(true);
            let mut file = folder
                .open_with(&temporary, &options)
                .map_err(|_error| FileError::HostFailure)?;
            let written = file.write_all(&bytes).and_then(|()| file.sync_all());
            let renamed = written.and_then(|()| folder.rename(&temporary, &folder, &name_owned));
            if renamed.is_err() {
                if let Err(error) = folder.remove_file(&temporary) {
                    tracing::warn!(%error, "a temporary module file stays, modules cannot see it");
                }
                return Err(FileError::HostFailure);
            }
            Ok(())
        })
        .await
        .map_err(|_error| FileError::HostFailure)??;

        if let Ok(mut entries) = self.entries.lock() {
            entries.retain(|key, _entry| !(key.0 == module && key.1 == name));
        }
        Ok(())
    }

    /// Deletes a file of the folder. A name that is not a plain file is refused.
    pub async fn delete(&self, module: &str, name: &str) -> Result<(), FileError> {
        if !valid_name(module) || !valid_name(name) {
            return Err(FileError::InvalidName);
        }
        let (root, writing) = (self.root.clone(), self.writing.clone());
        let (module_owned, name_owned) = (module.to_string(), name.to_string());

        tokio::task::spawn_blocking(move || {
            let _guard = writing.lock().map_err(|_error| FileError::HostFailure)?;
            let folder = open_folder(&root, &module_owned)?;
            let metadata = folder.symlink_metadata(&name_owned).map_err(|error| {
                if error.kind() == ::std::io::ErrorKind::NotFound {
                    FileError::NotFound
                } else {
                    FileError::HostFailure
                }
            })?;
            if !metadata.is_file() {
                return Err(FileError::InvalidName);
            }
            folder
                .remove_file(&name_owned)
                .map_err(|_error| FileError::HostFailure)
        })
        .await
        .map_err(|_error| FileError::HostFailure)??;

        if let Ok(mut entries) = self.entries.lock() {
            entries.retain(|key, _entry| !(key.0 == module && key.1 == name));
        }
        Ok(())
    }
}
