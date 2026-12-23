#![expect(
    clippy::panic_in_result_fn,
    reason = "tests return Result for setup and assert on behavior"
)]

use ::std::{error::Error, num::NonZeroUsize};

use super::*;

type Test = Result<(), Box<dyn Error>>;

fn limits(file: usize, folder: usize) -> ModuleFilesConfig {
    ModuleFilesConfig {
        max_file_bytes: NonZeroUsize::new(file).unwrap_or(NonZeroUsize::MIN),
        max_folder_bytes: NonZeroUsize::new(folder).unwrap_or(NonZeroUsize::MIN),
        recheck: ::std::time::Duration::from_secs(3600),
        ..ModuleFilesConfig::default()
    }
}

#[tokio::test]
async fn a_written_file_replaces_the_old_one_even_for_a_reader_that_cached_it() -> Test {
    let directory = tempfile::tempdir()?;
    let store = FileStore::new(directory.path().to_path_buf(), limits(100, 1000));

    store.write("m", "list.txt", b"one".to_vec()).await?;
    assert_eq!(store.read("m", "list.txt").await?.as_slice(), b"one");
    store.write("m", "list.txt", b"two".to_vec()).await?;

    // `recheck` is an hour, so only a dropped cache entry explains the new content.
    assert_eq!(store.read("m", "list.txt").await?.as_slice(), b"two");
    assert_eq!(store.list("m").await?, ["list.txt"]);
    Ok(())
}

#[tokio::test]
async fn names_that_leave_the_folder_are_refused_and_nothing_is_written() -> Test {
    let directory = tempfile::tempdir()?;
    let store = FileStore::new(directory.path().to_path_buf(), limits(100, 1000));

    for name in ["../x", "a/b", ".hidden", "", "/etc/x"] {
        assert_eq!(
            store.write("m", name, vec![1]).await,
            Err(FileError::InvalidName)
        );
        assert_eq!(store.delete("m", name).await, Err(FileError::InvalidName));
    }
    assert!(!directory.path().join("x").exists());
    assert_eq!(store.list("m").await?, Vec::<String>::new());
    Ok(())
}

#[tokio::test]
async fn a_file_over_the_limit_and_a_full_folder_are_refused() -> Test {
    let directory = tempfile::tempdir()?;
    let store = FileStore::new(directory.path().to_path_buf(), limits(10, 25));

    assert_eq!(
        store.write("m", "big", vec![0; 11]).await,
        Err(FileError::TooLarge)
    );
    store.write("m", "a", vec![0; 10]).await?;
    store.write("m", "b", vec![0; 10]).await?;
    assert_eq!(
        store.write("m", "c", vec![0; 10]).await,
        Err(FileError::Full)
    );
    // Replacing a file counts only what it adds.
    store.write("m", "a", vec![0; 5]).await?;
    store.write("m", "c", vec![0; 10]).await?;
    // A refused write leaves no temporary file behind.
    let names: Vec<_> = ::std::fs::read_dir(directory.path().join("m"))?
        .flatten()
        .collect();
    assert_eq!(names.len(), 3);
    Ok(())
}

#[tokio::test]
async fn delete_removes_files_only() -> Test {
    let directory = tempfile::tempdir()?;
    let store = FileStore::new(directory.path().to_path_buf(), limits(100, 1000));
    store.write("m", "a", vec![1]).await?;
    ::std::fs::create_dir(directory.path().join("m/folder"))?;
    ::std::os::unix::fs::symlink("/etc/passwd", directory.path().join("m/link"))?;

    assert_eq!(
        store.delete("m", "folder").await,
        Err(FileError::InvalidName)
    );
    assert_eq!(store.delete("m", "link").await, Err(FileError::InvalidName));
    assert_eq!(store.delete("m", "missing").await, Err(FileError::NotFound));
    store.delete("m", "a").await?;
    assert_eq!(store.read("m", "a").await, Err(FileError::NotFound));
    Ok(())
}
