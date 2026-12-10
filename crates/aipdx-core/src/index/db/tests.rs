//! Opening the index: the data directory, the files it creates and their modes, the
//! read-only open while another handle holds the writer lock, and errors without paths.

use std::fs;

use tempfile::TempDir;

use super::{DbError, IndexDb};
#[cfg(unix)]
use crate::index::fsmode::ModeRepair;
use crate::index::fsmode::{DATABASE_FILE, DataDir, IndexFile, LOCK_FILE};
use crate::index::lock::{LockAttempt, WriterLock};
use crate::testutil::{child_dir, retry_until_released, run_child};
#[cfg(unix)]
use crate::testutil::{mode_of, run_child_without_mask, set_mode};

/// Bytes of a file that stands where the data directory should be.
const CONTENT: &str = "not a directory";
#[cfg(unix)]
const OWNER_ONLY_DIR: u32 = 0o700;
#[cfg(unix)]
const OWNER_ONLY_FILE: u32 = 0o600;
/// Mode of a file created without an explicit mode and without a creation mask.
#[cfg(unix)]
const UNMASKED_FILE: u32 = 0o666;
/// A common mode of a file that others may read.
#[cfg(unix)]
const READABLE_BY_ALL: u32 = 0o644;
/// A common mode of a directory that others may enter.
#[cfg(unix)]
const OPEN_DIR: u32 = 0o755;

/// Takes the writer lock of `root` the way another handle would, without creating
/// any index file.
fn hold_the_lock(root: &TempDir) -> WriterLock {
    let dir = DataDir::prepare(root.path())
        .expect("prepare the data directory")
        .0;
    match WriterLock::try_acquire(&dir).expect("try the lock").0 {
        LockAttempt::Acquired(lock) => lock,
        LockAttempt::HeldElsewhere => panic!("the lock of a new directory is free"),
    }
}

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
    assert_eq!(mode_of(&data.join(LOCK_FILE)), OWNER_ONLY_FILE);
    assert_eq!(db.mode_repairs(), []);
    assert!(!db.is_readonly());
}

#[test]
fn second_open_is_read_only() {
    let root = TempDir::new().expect("temporary directory");

    let first = IndexDb::open(root.path()).expect("open the index");
    let second = IndexDb::open(root.path()).expect("open it again");

    assert!(!first.is_readonly());
    assert!(second.is_readonly());
}

#[test]
fn dropping_the_index_releases_the_writer_lock() {
    let root = TempDir::new().expect("temporary directory");
    let first = IndexDb::open(root.path()).expect("open the index");
    assert!(!first.is_readonly());

    drop(first);

    retry_until_released(|| {
        let db = IndexDb::open(root.path()).expect("open it again");
        (!db.is_readonly()).then_some(db)
    });
}

#[test]
fn another_process_opens_read_only() {
    let root = TempDir::new().expect("temporary directory");
    let db = IndexDb::open(root.path()).expect("open the index");
    assert!(!db.is_readonly());

    run_child(module_path!(), "child_expects_read_only", root.path());
}

/// Runs only in the process started by the test above, which holds the writer lock.
#[test]
#[ignore = "runs only as the child process of another test"]
fn child_expects_read_only() {
    let Some(root) = child_dir() else {
        return;
    };

    let db = IndexDb::open(&root).expect("open the index");

    assert!(db.is_readonly());
}

#[test]
fn read_only_open_creates_nothing() {
    let root = TempDir::new().expect("temporary directory");
    let _lock = hold_the_lock(&root);

    let db = IndexDb::open(root.path()).expect("open the index");

    assert!(db.is_readonly());
    let names: Vec<_> = fs::read_dir(root.path())
        .expect("list the directory")
        .map(|entry| entry.expect("an entry").file_name())
        .collect();
    assert_eq!(names, [LOCK_FILE]);
}

#[cfg(unix)]
#[test]
fn read_only_open_changes_no_index_file_mode() {
    let root = TempDir::new().expect("temporary directory");
    let _lock = hold_the_lock(&root);
    let database = root.path().join(DATABASE_FILE);
    let lock_file = root.path().join(LOCK_FILE);
    fs::write(&database, CONTENT).expect("write the database file");
    set_mode(&database, READABLE_BY_ALL);
    set_mode(&lock_file, READABLE_BY_ALL);
    set_mode(root.path(), OPEN_DIR);

    let db = IndexDb::open(root.path()).expect("open the index");

    assert!(db.is_readonly());
    assert_eq!(mode_of(&database), READABLE_BY_ALL);
    // The lock file has to be opened to try the lock; it and its directory are set.
    assert_eq!(mode_of(&lock_file), OWNER_ONLY_FILE);
    assert_eq!(mode_of(root.path()), OWNER_ONLY_DIR);
    assert_eq!(
        db.mode_repairs(),
        [
            ModeRepair {
                file: IndexFile::DataDir,
                previous_mode: OPEN_DIR,
            },
            ModeRepair {
                file: IndexFile::Lock,
                previous_mode: READABLE_BY_ALL,
            },
        ]
    );
}

#[cfg(unix)]
#[test]
fn reports_every_mode_it_replaced() {
    let root = TempDir::new().expect("temporary directory");
    let data = root.path().join("data");
    fs::create_dir(&data).expect("create the directory");
    for name in [LOCK_FILE, DATABASE_FILE, "index.db-wal"] {
        let path = data.join(name);
        fs::write(&path, CONTENT).expect("write a file of the index");
        set_mode(&path, READABLE_BY_ALL);
    }
    set_mode(&data, OPEN_DIR);
    let expected = [
        (IndexFile::DataDir, OPEN_DIR),
        (IndexFile::Lock, READABLE_BY_ALL),
        (IndexFile::Database, READABLE_BY_ALL),
        (IndexFile::Wal, READABLE_BY_ALL),
    ];

    let db = IndexDb::open(&data).expect("open the index");

    assert!(!db.is_readonly());
    let repairs = db.mode_repairs();
    assert_eq!(repairs.len(), expected.len(), "{repairs:?}");
    for (file, previous_mode) in expected {
        let repair = ModeRepair {
            file,
            previous_mode,
        };
        assert!(repairs.contains(&repair), "{repair:?} in {repairs:?}");
    }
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
    let no_lock = root.path().join("no-lock");
    fs::create_dir_all(no_lock.join(LOCK_FILE)).expect("a directory as lock file");

    let errors = [
        IndexDb::open(&file).err(),
        IndexDb::open(&below_a_file).err(),
        IndexDb::open(&blocked).err(),
        IndexDb::open(&no_lock).err(),
    ];

    assert_eq!(errors[0], Some(DbError::NotADirectory));
    assert!(matches!(errors[1], Some(DbError::DataDir(_))));
    assert!(matches!(
        errors[2],
        Some(DbError::NotARegularFile(IndexFile::Database) | DbError::File(IndexFile::Database, _))
    ));
    assert!(matches!(errors[3], Some(DbError::File(IndexFile::Lock, _))));
    let root_text = root.path().to_string_lossy();
    for error in errors.into_iter().flatten() {
        for text in [error.to_string(), format!("{error:?}")] {
            assert!(!text.contains(root_text.as_ref()), "{text}");
            assert!(!text.contains('/') && !text.contains('\\'), "{text}");
        }
    }
}
