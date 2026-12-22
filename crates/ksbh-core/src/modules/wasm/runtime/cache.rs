/// The on-disk cache of compiled modules. `None` when there is no usable directory, and modules
/// are then compiled on every start.
pub(super) fn open(configured: Option<::std::path::PathBuf>) -> Option<wasmtime::Cache> {
    let directory = match configured {
        Some(directory) => directory,
        None => {
            let base = match ::std::env::var_os("XDG_CACHE_HOME") {
                Some(base) => ::std::path::PathBuf::from(base),
                None => ::std::path::PathBuf::from(::std::env::var_os("HOME")?).join(".cache"),
            };
            base.join("ksbh/modules")
        }
    };

    let opened = ::std::fs::create_dir_all(&directory)
        // The cache holds native code. This also fails when someone else owns the directory.
        .and_then(|()| {
            use ::std::os::unix::fs::PermissionsExt;
            let owner_only = ::std::fs::Permissions::from_mode(0o700);
            ::std::fs::set_permissions(&directory, owner_only)
        })
        .and_then(|()| ::std::path::absolute(&directory))
        .map_err(wasmtime::Error::from)
        .and_then(|absolute| {
            let mut cache = wasmtime::CacheConfig::new();
            cache.with_directory(absolute);
            wasmtime::Cache::new(cache)
        });

    match opened {
        Ok(cache) => Some(cache),
        Err(error) => {
            tracing::info!(?directory, %error, "compiled modules will not be cached");
            None
        }
    }
}
