//! Opening the index: the data directory, the files it creates and their modes, and
//! errors without paths.

use std::fs;

use tempfile::TempDir;

use super::{DbError, IndexDb};
use crate::index::fsmode::{DATABASE_FILE, IndexFile};
#[cfg(unix)]
use crate::testutil::{child_dir, mode_of, run_child_without_mask};

/// Bytes of a file that stands where the data directory should be.
const CONTENT: &str = "not a directory";
#[cfg(unix)]
const OWNER_ONLY_DIR: u32 = 0o700;
#[cfg(unix)]
const OWNER_ONLY_FILE: u32 = 0o600;
/// Mode of a file created without an explicit mode and without a creation mask.
#[cfg(unix)]
const UNMASKED_FILE: u32 = 0o666;

#[cfg(unix)]
#[test]
fn creates_owner_only_files_in_a_fresh_process() {
    let root = TempDir::new().expect("temporary directory");
    run_child_without_mask(
        module_path!(),
        "child_creates_owner_only_files",
        root.path(),
    );
}

/// Runs only in the process started by the test above, whose creation mask removes
/// nothing: every mode seen here is the one the code asked for.
#[cfg(unix)]
#[test]
#[ignore = "runs only as the child process of another test"]
fn child_creates_owner_only_files() {
    let Some(root) = child_dir() else {
        return;
    };
    let probe = root.join("probe");
    fs::write(&probe, CONTENT).expect("write a probe file");
    assert_eq!(
        mode_of(&probe),
        UNMASKED_FILE,
        "the creation mask is not empty"
    );
    let parent = root.join("parent");
    let data = parent.join("data");

    let db = IndexDb::open(&data).expect("open the index");

    assert_eq!(mode_of(&parent), OWNER_ONLY_DIR);
    assert_eq!(mode_of(&data), OWNER_ONLY_DIR);
    assert_eq!(mode_of(&data.join(DATABASE_FILE)), OWNER_ONLY_FILE);
    assert_eq!(db.mode_repairs(), []);
}

#[cfg(unix)]
#[test]
fn resolves_a_linked_data_directory() {
    let root = TempDir::new().expect("temporary directory");
    let real = root.path().join("real");
    fs::create_dir(&real).expect("create the directory");
    let link = root.path().join("link");
    std::os::unix::fs::symlink(&real, &link).expect("link the directory");

    let db = IndexDb::open(&link).expect("open the index");

    assert_eq!(db.data_dir(), fs::canonicalize(&real).expect("resolve"));
    assert!(real.join(DATABASE_FILE).is_file());
}

#[test]
fn errors_name_no_path() {
    let root = TempDir::new().expect("temporary directory");
    let file = root.path().join("data");
    fs::write(&file, CONTENT).expect("write a file");
    let below_a_file = file.join("data");
    let blocked = root.path().join("blocked");
    fs::create_dir_all(blocked.join(DATABASE_FILE)).expect("a directory as database");

    let errors = [
        IndexDb::open(&file).err(),
        IndexDb::open(&below_a_file).err(),
        IndexDb::open(&blocked).err(),
    ];

    assert_eq!(errors[0], Some(DbError::NotADirectory));
    assert!(matches!(errors[1], Some(DbError::DataDir(_))));
    assert!(matches!(
        errors[2],
        Some(DbError::NotARegularFile(IndexFile::Database) | DbError::File(IndexFile::Database, _))
    ));
    let root_text = root.path().to_string_lossy();
    for error in errors.into_iter().flatten() {
        for text in [error.to_string(), format!("{error:?}")] {
            assert!(!text.contains(root_text.as_ref()), "{text}");
            assert!(!text.contains('/') && !text.contains('\\'), "{text}");
        }
    }
}
