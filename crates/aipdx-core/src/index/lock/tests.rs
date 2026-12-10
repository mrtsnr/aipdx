//! Writer lock: one holder at a time, release on drop and the lock file itself.

use std::fs;

use tempfile::TempDir;

use super::{LockAttempt, WriterLock};
use crate::index::fsmode::{DataDir, LOCK_FILE};
#[cfg(unix)]
use crate::index::{
    db::DbError,
    fsmode::{IndexFile, ModeRepair},
};
use crate::testutil::retry_until_released;
#[cfg(unix)]
use crate::testutil::{mode_of, set_mode};

/// Bytes in a lock file that the lock must keep.
const CONTENT: &str = "left by an earlier holder";
#[cfg(unix)]
const OWNER_ONLY_FILE: u32 = 0o600;
/// A common mode of a file that others may read.
#[cfg(unix)]
const READABLE_BY_ALL: u32 = 0o644;
/// Program that creates a named pipe.
#[cfg(unix)]
const MAKE_FIFO: &str = "mkfifo";

fn prepared(root: &TempDir) -> DataDir {
    DataDir::prepare(root.path())
        .expect("prepare the data directory")
        .0
}

fn attempt(dir: &DataDir) -> LockAttempt {
    WriterLock::try_acquire(dir).expect("try the lock").0
}

#[test]
fn second_handle_cannot_take_the_writer_lock() {
    let root = TempDir::new().expect("temporary directory");
    let dir = prepared(&root);

    let first = attempt(&dir);
    let second = attempt(&dir);

    assert!(matches!(first, LockAttempt::Acquired(_)));
    assert!(matches!(second, LockAttempt::HeldElsewhere));
}

#[test]
fn dropping_the_lock_releases_it() {
    let root = TempDir::new().expect("temporary directory");
    let dir = prepared(&root);
    let first = attempt(&dir);
    assert!(matches!(first, LockAttempt::Acquired(_)));

    drop(first);

    retry_until_released(|| match attempt(&dir) {
        LockAttempt::Acquired(lock) => Some(lock),
        LockAttempt::HeldElsewhere => None,
    });
}

#[test]
fn never_truncates_the_lock_file() {
    let root = TempDir::new().expect("temporary directory");
    let dir = prepared(&root);
    let path = dir.path().join(LOCK_FILE);
    fs::write(&path, CONTENT).expect("write the lock file");

    let lock = attempt(&dir);

    assert!(matches!(lock, LockAttempt::Acquired(_)));
    // Windows refuses to read a range that another handle has locked.
    drop(lock);
    assert_eq!(fs::read_to_string(&path).expect("read it back"), CONTENT);
}

#[cfg(unix)]
#[test]
fn tightens_the_mode_of_an_existing_lock_file() {
    let root = TempDir::new().expect("temporary directory");
    let dir = prepared(&root);
    let path = dir.path().join(LOCK_FILE);
    fs::write(&path, CONTENT).expect("write the lock file");
    set_mode(&path, READABLE_BY_ALL);

    let (lock, repair) = WriterLock::try_acquire(&dir).expect("try the lock");

    assert!(matches!(lock, LockAttempt::Acquired(_)));
    assert_eq!(mode_of(&path), OWNER_ONLY_FILE);
    assert_eq!(
        repair,
        Some(ModeRepair {
            file: IndexFile::Lock,
            previous_mode: READABLE_BY_ALL,
        })
    );
}

#[cfg(unix)]
#[test]
fn refuses_a_lock_file_that_is_a_link() {
    let root = TempDir::new().expect("temporary directory");
    let outside = root.path().join("outside");
    fs::write(&outside, CONTENT).expect("write the target");
    set_mode(&outside, READABLE_BY_ALL);
    let dir = DataDir::prepare(&root.path().join("data"))
        .expect("prepare the data directory")
        .0;
    std::os::unix::fs::symlink(&outside, dir.path().join(LOCK_FILE)).expect("link");

    let error = WriterLock::try_acquire(&dir).err();

    assert!(matches!(error, Some(DbError::File(IndexFile::Lock, _))));
    assert_eq!(mode_of(&outside), READABLE_BY_ALL);
}

#[cfg(unix)]
#[test]
fn refuses_a_lock_file_that_is_not_a_regular_file() {
    let root = TempDir::new().expect("temporary directory");
    let dir = prepared(&root);
    let status = std::process::Command::new(MAKE_FIFO)
        .arg(dir.path().join(LOCK_FILE))
        .status()
        .expect("run mkfifo");
    assert!(status.success());

    assert_eq!(
        WriterLock::try_acquire(&dir).err(),
        Some(DbError::NotARegularFile(IndexFile::Lock))
    );
}
