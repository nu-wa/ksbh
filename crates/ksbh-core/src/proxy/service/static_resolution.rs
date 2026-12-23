use ::std::path::{Path, PathBuf};

#[derive(Debug)]
pub(super) enum StaticError {
    BadRequest,
    Forbidden,
    NotFound,
    Io(::std::io::Error),
}

#[expect(
    clippy::large_enum_variant,
    reason = "one short-lived value per request, boxing would allocate"
)]
pub(super) enum StaticResource {
    File {
        path: PathBuf,
        file: tokio::fs::File,
        metadata: ::std::fs::Metadata,
    },
    RedirectToSlash,
    Listing {
        entries: Vec<ksbh_ui::listing::ListingEntry>,
    },
}

impl super::ProxyService {
    async fn checked_metadata(
        root: &Path,
        path: &Path,
    ) -> Result<::std::fs::Metadata, StaticError> {
        let relative = path
            .strip_prefix(root)
            .map_err(|_error| StaticError::Forbidden)?;

        let mut current = root.to_path_buf();
        let mut final_metadata = None;

        for component in relative.components() {
            let ::std::path::Component::Normal(component) = component else {
                return Err(StaticError::Forbidden);
            };

            current.push(component);

            let metadata = match tokio::fs::symlink_metadata(&current).await {
                Ok(metadata) => metadata,
                Err(error) if error.kind() == ::std::io::ErrorKind::NotFound => {
                    return Err(StaticError::NotFound);
                }
                Err(error) => return Err(StaticError::Io(error)),
            };

            if metadata.file_type().is_symlink() {
                return Err(StaticError::Forbidden);
            }

            if current != path && !metadata.is_dir() {
                return Err(StaticError::NotFound);
            }

            final_metadata = Some(metadata);
        }

        final_metadata.ok_or(StaticError::NotFound)
    }

    pub(super) async fn resolve_static(
        root: &Path,
        host: &str,
        raw_path: &str,
        list_directory: bool,
    ) -> Result<StaticResource, StaticError> {
        let path = Self::static_path(root, host, raw_path)?;
        let metadata = Self::checked_metadata(root, &path).await?;

        let (path, metadata) = if metadata.is_dir() {
            let index = path.join("index.html");
            let index_file = match Self::checked_metadata(root, &index).await {
                Ok(index_metadata) if index_metadata.is_file() => Some((index, index_metadata)),
                Ok(_) | Err(StaticError::NotFound) => None,
                Err(error) => return Err(error),
            };

            if !raw_path.ends_with('/') {
                return if index_file.is_some() || list_directory {
                    Ok(StaticResource::RedirectToSlash)
                } else {
                    Err(StaticError::NotFound)
                };
            }

            match index_file {
                Some(index_file) => index_file,
                None => {
                    if !list_directory {
                        return Err(StaticError::NotFound);
                    }

                    let mut entries = Vec::new();
                    let mut dir = tokio::fs::read_dir(&path).await.map_err(StaticError::Io)?;

                    while let Some(entry) = dir.next_entry().await.map_err(StaticError::Io)? {
                        let (Ok(name), Ok(file_type)) =
                            (entry.file_name().into_string(), entry.file_type().await)
                        else {
                            continue;
                        };

                        if file_type.is_symlink() {
                            continue;
                        }

                        let is_dir = file_type.is_dir();
                        let slash = if is_dir { "/" } else { "" };

                        entries.push(ksbh_ui::listing::ListingEntry {
                            href: format!("{}{slash}", urlencoding::encode(&name)),
                            name,
                            is_dir,
                        });
                    }

                    entries.sort_by(|a, b| a.name.cmp(&b.name));

                    return Ok(StaticResource::Listing { entries });
                }
            }
        } else {
            if raw_path.ends_with('/') {
                return Err(StaticError::NotFound);
            }

            (path, metadata)
        };

        if !metadata.is_file() {
            return Err(StaticError::NotFound);
        }

        let file = match tokio::fs::File::open(&path).await {
            Ok(file) => file,
            Err(error) if error.kind() == ::std::io::ErrorKind::NotFound => {
                return Err(StaticError::NotFound);
            }
            Err(error) => return Err(StaticError::Io(error)),
        };

        let metadata = file.metadata().await.map_err(StaticError::Io)?;

        if !metadata.is_file() {
            return Err(StaticError::NotFound);
        }

        Ok(StaticResource::File {
            file,
            metadata,
            path,
        })
    }

    fn static_path(root: &Path, host: &str, raw_path: &str) -> Result<PathBuf, StaticError> {
        if host.is_empty() || host == "." || host == ".." || host.contains(['/', '\\', '\0']) {
            return Err(StaticError::BadRequest);
        }

        if !raw_path.starts_with('/') {
            return Err(StaticError::BadRequest);
        }

        let mut p = root.join(host);
        let split = raw_path.split('/');

        for s in split.into_iter() {
            let bytes = s.as_bytes();

            if bytes.iter().enumerate().any(|(index, byte)| {
                *byte == b'%'
                    && (index + 2 >= bytes.len()
                        || !bytes.get(index + 1).is_some_and(u8::is_ascii_hexdigit)
                        || !bytes.get(index + 2).is_some_and(u8::is_ascii_hexdigit))
            }) {
                return Err(StaticError::BadRequest);
            }

            let segment = urlencoding::decode(s).map_err(|_error| StaticError::BadRequest)?;

            if segment.contains(['\\', '/', '\0']) {
                return Err(StaticError::BadRequest);
            }

            if segment == "." || segment == ".." {
                return Err(StaticError::Forbidden);
            }

            if !segment.is_empty() {
                p.push(segment.as_ref());
            }
        }

        Ok(p)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_path_cannot_leave_the_folder_of_its_host() {
        let resolve = |host: &str, path: &str| {
            crate::proxy::service::ProxyService::static_path(Path::new("/root"), host, path).ok()
        };
        assert_eq!(
            resolve("a.test", "/b//c%20d"),
            Some(PathBuf::from("/root/a.test/b/c d"))
        );
        for path in ["/..", "/%2e%2e/x", "/..%2fx", "/a%5cb", "/%00", "/%zz", "x"] {
            assert_eq!(resolve("a.test", path), None, "{path}");
        }
        for host in ["", ".", "..", "a/b", "a\\b"] {
            assert_eq!(resolve(host, "/x"), None, "{host}");
        }
    }
}
