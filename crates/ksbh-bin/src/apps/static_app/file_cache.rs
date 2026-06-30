use ksbh_types::{KsbhHashMap, KsbhPathBuf, KsbhStr};

use ksbh_core::KsbhArc;

#[derive(Clone)]
pub(crate) struct FileMeta {
    pub mmap: KsbhArc<memmap2::Mmap>,
    pub length: usize,
    pub modified: ::std::time::SystemTime,
    pub etag: KsbhStr,
    pub mime: KsbhStr,
}

pub(crate) struct FileCache {
    pub files: KsbhArc<tokio::sync::RwLock<KsbhHashMap<KsbhPathBuf, FileMeta>>>,
}

impl FileCache {
    pub fn new() -> Self {
        Self {
            files: KsbhArc::new(tokio::sync::RwLock::new(KsbhHashMap::new())),
        }
    }

    pub async fn get(&self, path: &::std::path::Path) -> Option<FileMeta> {
        let meta = ::std::fs::metadata(path).ok()?;
        let modified = meta.modified().ok()?;
        let length = meta.len() as usize;

        let mut map = self.files.write().await;
        let path_key: KsbhPathBuf = KsbhPathBuf::from(path.to_path_buf());
        if let Some(cached) = map.get(&path_key)
            && cached.modified == modified
        {
            return Some(cached.clone());
        }

        let file = ::std::fs::File::open(path).ok()?;
        let mmap = unsafe { memmap2::Mmap::map(&file).ok()? };
        let mmap: KsbhArc<memmap2::Mmap> = KsbhArc::new(mmap);

        let etag = KsbhStr::from(format!(
            "\"{:x}-{:x}\"",
            modified
                .duration_since(::std::time::UNIX_EPOCH)
                .ok()?
                .as_secs(),
            length
        ));

        let new_meta = FileMeta {
            mmap,
            length,
            modified,
            etag,
            mime: KsbhStr::from(
                mime_guess::from_path(path)
                    .first_or_octet_stream()
                    .essence_str(),
            ),
        };
        map.insert(path_key, new_meta.clone());
        Some(new_meta)
    }
}
