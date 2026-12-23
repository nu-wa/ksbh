#![expect(
    clippy::panic_in_result_fn,
    reason = "tests return Result for setup and assert on behavior"
)]

use ::std::{
    error::Error,
    net::IpAddr,
    num::NonZeroUsize,
    os::unix::fs::{PermissionsExt, symlink},
    time::Duration,
};

use super::*;

type Test = Result<(), Box<dyn Error>>;

fn bytes(count: usize) -> NonZeroUsize {
    NonZeroUsize::new(count).unwrap_or(NonZeroUsize::MIN)
}

/// A store over a temporary directory, checking for changes on every read.
fn store(directory: &tempfile::TempDir) -> FileStore {
    let config = ModuleFilesConfig {
        recheck: Duration::ZERO,
        ..ModuleFilesConfig::default()
    };
    FileStore::new(directory.path().to_path_buf(), config)
}

fn address(text: &str) -> Result<IpAddr, Box<dyn Error>> {
    Ok(text.parse()?)
}

#[test]
fn the_longest_network_wins_and_a_bare_address_is_a_host() -> Test {
    let set = CidrSet::parse(
        "# offices\n10.0.0.0/8 wide\n10.1.0.0/16 narrow\n192.0.2.7 host\n\n2001:db8::/32 v6\n",
    )
    .ok_or("a valid file did not parse")?;

    assert_eq!(set.find(address("10.1.2.3")?), Some("narrow"));
    assert_eq!(set.find(address("10.2.2.3")?), Some("wide"));
    assert_eq!(set.find(address("192.0.2.7")?), Some("host"));
    assert_eq!(set.find(address("192.0.2.8")?), None);
    assert_eq!(set.find(address("2001:db8::1")?), Some("v6"));
    assert_eq!(set.find(address("2001:db9::1")?), None);
    // An IPv4 client that arrives on a dual-stack socket is still an IPv4 client.
    assert_eq!(set.find(address("::ffff:10.1.2.3")?), Some("narrow"));
    Ok(())
}

#[test]
fn a_zero_length_network_holds_everything_and_a_line_without_a_label_has_an_empty_one() -> Test {
    let set = CidrSet::parse("0.0.0.0/0\n").ok_or("a valid file did not parse")?;

    assert_eq!(set.find(address("203.0.113.9")?), Some(""));
    assert_eq!(set.find(address("2001:db8::1")?), None);
    Ok(())
}

#[test]
fn a_line_that_is_not_a_network_rejects_the_file() {
    assert!(CidrSet::parse("10.0.0.0/8\nnot-a-network\n").is_none());
    assert!(CidrSet::parse("10.0.0.0/33\n").is_none());
}

#[tokio::test]
async fn the_folder_is_created_private_and_a_file_in_it_is_read() -> Test {
    let directory = tempfile::tempdir()?;
    let store = store(&directory);

    assert_eq!(
        store.read("module", "a.txt").await,
        Err(FileError::NotFound)
    );
    let mode = ::std::fs::metadata(directory.path().join("module"))?
        .permissions()
        .mode();
    assert_eq!(mode & 0o777, 0o700);

    ::std::fs::write(directory.path().join("module/a.txt"), b"hello")?;
    assert_eq!(store.read("module", "a.txt").await?.as_slice(), b"hello");
    Ok(())
}

#[tokio::test]
async fn names_that_leave_the_folder_or_hide_in_it_are_refused() -> Test {
    let directory = tempfile::tempdir()?;
    ::std::fs::write(directory.path().join("secret"), b"secret")?;
    let store = store(&directory);

    for name in [
        "../secret",
        "/etc/passwd",
        "a/b",
        ".hidden",
        "..",
        "",
        "a b",
        "é",
    ] {
        assert_eq!(
            store.read("module", name).await,
            Err(FileError::InvalidName),
            "name `{name}`"
        );
    }
    for module in ["..", ".", "a/b", ""] {
        assert_eq!(
            store.read(module, "a.txt").await,
            Err(FileError::InvalidName),
            "module `{module}`"
        );
    }
    Ok(())
}

#[tokio::test]
async fn a_symlink_is_not_followed_even_to_a_file_in_the_folder() -> Test {
    let directory = tempfile::tempdir()?;
    let elsewhere = tempfile::tempdir()?;
    ::std::fs::write(elsewhere.path().join("outside"), b"outside")?;
    let store = store(&directory);
    store.list("module").await?;
    let folder = directory.path().join("module");
    ::std::fs::write(folder.join("inside"), b"inside")?;
    symlink(elsewhere.path().join("outside"), folder.join("out"))?;
    symlink(folder.join("inside"), folder.join("in"))?;
    symlink(elsewhere.path(), folder.join("dir"))?;

    for name in ["out", "in", "dir"] {
        assert_eq!(
            store.read("module", name).await,
            Err(FileError::InvalidName),
            "symlink `{name}`"
        );
    }
    assert_eq!(store.list("module").await?, ["inside"]);
    Ok(())
}

#[tokio::test]
async fn a_file_over_the_limit_is_refused() -> Test {
    let directory = tempfile::tempdir()?;
    let config = ModuleFilesConfig {
        max_file_bytes: bytes(10),
        ..ModuleFilesConfig::default()
    };
    let store = FileStore::new(directory.path().to_path_buf(), config);
    store.list("module").await?;
    ::std::fs::write(directory.path().join("module/small"), [0u8; 10])?;
    ::std::fs::write(directory.path().join("module/big"), [0u8; 11])?;

    assert_eq!(
        store.read("module", "small").await.map(|bytes| bytes.len()),
        Ok(10)
    );
    assert_eq!(store.read("module", "big").await, Err(FileError::TooLarge));
    Ok(())
}

#[tokio::test]
async fn lookups_parse_the_file_once_for_the_kind_asked() -> Test {
    let directory = tempfile::tempdir()?;
    let store = store(&directory);
    store.list("module").await?;
    let folder = directory.path().join("module");
    ::std::fs::write(folder.join("nets"), "10.0.0.0/8 office\n")?;
    ::std::fs::write(folder.join("pairs"), "# keys\nalpha one\nbeta\n")?;

    let found = store
        .match_ip("module", "nets", address("10.9.9.9")?)
        .await?;
    assert_eq!(found.as_deref(), Some("office"));
    assert_eq!(
        store.get("module", "pairs", "alpha").await?.as_deref(),
        Some("one")
    );
    assert_eq!(
        store.get("module", "pairs", "beta").await?.as_deref(),
        Some("")
    );
    assert_eq!(store.get("module", "pairs", "gamma").await?, None);
    assert_eq!(
        store
            .match_ip("module", "pairs", address("10.9.9.9")?)
            .await,
        Err(FileError::InvalidFormat)
    );
    Ok(())
}

#[tokio::test]
async fn a_changed_file_is_read_again() -> Test {
    let directory = tempfile::tempdir()?;
    let store = store(&directory);
    store.list("module").await?;
    let path = directory.path().join("module/list");
    ::std::fs::write(&path, "10.0.0.0/8 old\n")?;
    let client = address("10.1.1.1")?;

    assert_eq!(
        store.match_ip("module", "list", client).await?.as_deref(),
        Some("old")
    );
    ::std::fs::write(&path, "10.0.0.0/8 newer\n")?;
    assert_eq!(
        store.match_ip("module", "list", client).await?.as_deref(),
        Some("newer")
    );
    Ok(())
}

#[tokio::test]
async fn a_new_version_that_does_not_parse_leaves_the_old_one_in_use() -> Test {
    let directory = tempfile::tempdir()?;
    let store = store(&directory);
    store.list("module").await?;
    let path = directory.path().join("module/list");
    ::std::fs::write(&path, "10.0.0.0/8 good\n")?;
    let client = address("10.1.1.1")?;
    assert_eq!(
        store.match_ip("module", "list", client).await?.as_deref(),
        Some("good")
    );

    ::std::fs::write(&path, "half written, not a network\n")?;
    assert_eq!(
        store.match_ip("module", "list", client).await?.as_deref(),
        Some("good")
    );

    // Nothing was read before, so there is nothing to keep.
    ::std::fs::write(directory.path().join("module/fresh"), "garbage\n")?;
    assert_eq!(
        store.match_ip("module", "fresh", client).await,
        Err(FileError::InvalidFormat)
    );
    Ok(())
}

#[tokio::test]
async fn a_file_nobody_reads_is_dropped_from_memory() -> Test {
    let directory = tempfile::tempdir()?;
    let config = ModuleFilesConfig {
        cache_idle: Duration::from_millis(20),
        ..ModuleFilesConfig::default()
    };
    let store = FileStore::new(directory.path().to_path_buf(), config);
    store.list("module").await?;
    ::std::fs::write(directory.path().join("module/a"), b"a")?;

    store.read("module", "a").await?;
    assert_eq!(store.entries.lock().map_err(|_error| "poisoned")?.len(), 1);
    store.expire();
    assert_eq!(store.entries.lock().map_err(|_error| "poisoned")?.len(), 1);

    tokio::time::sleep(Duration::from_millis(40)).await;
    store.expire();
    assert_eq!(store.entries.lock().map_err(|_error| "poisoned")?.len(), 0);
    assert_eq!(store.read("module", "a").await?.as_slice(), b"a");
    Ok(())
}

#[tokio::test]
async fn files_in_memory_stay_within_the_budget_and_the_least_recent_goes_first() -> Test {
    let directory = tempfile::tempdir()?;
    let config = ModuleFilesConfig {
        cache_bytes: bytes(25),
        ..ModuleFilesConfig::default()
    };
    let store = FileStore::new(directory.path().to_path_buf(), config);
    store.list("module").await?;
    for name in ["a", "b", "c"] {
        ::std::fs::write(directory.path().join("module").join(name), [0u8; 10])?;
    }
    ::std::fs::write(directory.path().join("module/huge"), [0u8; 26])?;

    for name in ["a", "b", "c"] {
        store.read("module", name).await?;
        tokio::time::sleep(Duration::from_millis(2)).await;
    }
    let kept: Vec<String> = {
        let entries = store.entries.lock().map_err(|_error| "poisoned")?;
        let mut names: Vec<String> = entries.keys().map(|key| key.1.clone()).collect();
        names.sort();
        names
    };
    assert_eq!(kept, ["b", "c"]);

    // Too big to keep is still served, and keeps nothing else out.
    assert_eq!(store.read("module", "huge").await?.len(), 26);
    assert_eq!(store.entries.lock().map_err(|_error| "poisoned")?.len(), 2);
    Ok(())
}

#[test]
fn an_ipv4_mapped_entry_matches_the_ipv4_client() -> Test {
    let set = CidrSet::parse("::ffff:203.0.113.7 one\n::ffff:198.51.100.0/120 many\n")
        .ok_or("a valid file did not parse")?;
    assert_eq!(set.find(address("203.0.113.7")?), Some("one"));
    assert_eq!(set.find(address("::ffff:198.51.100.9")?), Some("many"));
    Ok(())
}
