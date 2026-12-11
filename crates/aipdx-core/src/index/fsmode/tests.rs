//! Data directory: creation, refused entries and the modes of the index files.

use std::fs;
#[cfg(unix)]
use std::io;
use std::path::Path;

use tempfile::TempDir;

use super::{DATABASE_FILE, DataDir};
#[cfg(unix)]
use super::{IndexFile, ModeRepair, restrict_umask, skip_if_gone, tighten_index_file};
use crate::index::db::DbError;
#[cfg(unix)]
use crate::testutil::{child_dir, mode_of, run_child_without_mask, set_mode};

/// Bytes of an index file that the code must keep.
const CONTENT: &str = "existing index content";
#[cfg(unix)]
const OWNER_ONLY_DIR: u32 = 0o700;
#[cfg(unix)]
const OWNER_ONLY_FILE: u32 = 0o600;
/// Mode of a file created without an explicit mode and without a creation mask.
#[cfg(unix)]
const UNMASKED_FILE: u32 = 0o666;
/// Mode of a directory created without an explicit mode and without a creation mask.
#[cfg(unix)]
const UNMASKED_DIR: u32 = 0o777;
/// A common mode of a file that others may read.
#[cfg(unix)]
const READABLE_BY_ALL: u32 = 0o644;
/// A common mode of a directory that others may enter.
#[cfg(unix)]
const OPEN_DIR: u32 = 0o755;
/// A mode that lets nobody open the file, its owner included.
#[cfg(unix)]
const NO_ACCESS: u32 = 0o000;
/// An owner-only file mode with the set-user-ID bit.
#[cfg(unix)]
const SET_USER_ID_FILE: u32 = 0o4600;
/// An owner-only directory mode with the sticky bit.
#[cfg(unix)]
const STICKY_DIR: u32 = 0o1700;
/// A directory mode that lets its owner enter it and add entries, but not list it.
#[cfg(unix)]
const UNLISTABLE_DIR: u32 = 0o300;
/// A directory mode that lets its owner list and enter it, but not add entries.
#[cfg(unix)]
const READ_ONLY_DIR: u32 = 0o500;

fn prepared(path: &Path) -> DataDir {
    DataDir::prepare(path)
        .expect("prepare the data directory")
        .0
}

#[test]
fn refuses_a_data_directory_that_is_a_file() {
    let root = TempDir::new().expect("temporary directory");
    let path = root.path().join("data");
    fs::write(&path, CONTENT).expect("write a file");

    assert_eq!(DataDir::prepare(&path).err(), Some(DbError::NotADirectory));
}

#[cfg(unix)]
#[test]
fn reports_a_data_directory_it_cannot_create() {
    let root = TempDir::new().expect("temporary directory");
    let parent = root.path().join("parent");
    fs::create_dir(&parent).expect("create the parent");
    set_mode(&parent, READ_ONLY_DIR);
    // A privileged user adds entries anywhere; then there is nothing to check here.
    let writable = fs::create_dir(parent.join("probe")).is_ok();

    let result = DataDir::prepare(&parent.join("data")).err();

    set_mode(&parent, OWNER_ONLY_DIR);
    if !writable {
        assert_eq!(
            result,
            Some(DbError::DataDir(io::ErrorKind::PermissionDenied))
        );
    }
}

#[test]
fn creates_a_missing_database_file() {
    let root = TempDir::new().expect("temporary directory");
    let dir = prepared(&root.path().join("data"));

    dir.ensure_database_file()
        .expect("create the database file");

    assert!(dir.path().join(DATABASE_FILE).is_file());
}

#[test]
fn precreation_keeps_an_existing_database() {
    let root = TempDir::new().expect("temporary directory");
    let dir = prepared(root.path());
    let database = dir.path().join(DATABASE_FILE);
    fs::write(&database, CONTENT).expect("write the database file");

    dir.ensure_database_file().expect("keep the database file");

    assert_eq!(
        fs::read_to_string(&database).expect("read it back"),
        CONTENT
    );
}

#[cfg(unix)]
#[test]
fn tightens_a_too_open_data_directory() {
    let root = TempDir::new().expect("temporary directory");
    let path = root.path().join("data");
    fs::create_dir(&path).expect("create the directory");
    set_mode(&path, OPEN_DIR);

    let (_dir, repair) = DataDir::prepare(&path).expect("prepare the data directory");

    assert_eq!(mode_of(&path), OWNER_ONLY_DIR);
    assert_eq!(
        repair,
        Some(ModeRepair {
            file: IndexFile::DataDir,
            previous_mode: OPEN_DIR,
        })
    );
}

#[cfg(unix)]
#[test]
fn clears_special_bits_of_the_data_directory() {
    let root = TempDir::new().expect("temporary directory");
    let path = root.path().join("data");
    fs::create_dir(&path).expect("create the directory");
    set_mode(&path, STICKY_DIR);

    let (_dir, repair) = DataDir::prepare(&path).expect("prepare the data directory");

    assert_eq!(mode_of(&path), OWNER_ONLY_DIR);
    assert_eq!(
        repair,
        Some(ModeRepair {
            file: IndexFile::DataDir,
            previous_mode: STICKY_DIR,
        })
    );
}

#[cfg(unix)]
#[test]
fn reports_a_data_directory_it_cannot_list() {
    let root = TempDir::new().expect("temporary directory");
    let dir = prepared(root.path());
    set_mode(dir.path(), UNLISTABLE_DIR);
    // A privileged user lists any directory; then there is nothing to check here.
    let listable = fs::read_dir(dir.path()).is_ok();

    let result = dir.tighten_index_file_modes();

    set_mode(dir.path(), OWNER_ONLY_DIR);
    if !listable {
        assert_eq!(
            result,
            Err(DbError::DataDir(io::ErrorKind::PermissionDenied))
        );
    }
}

#[cfg(unix)]
#[test]
fn refuses_a_database_file_that_is_a_link() {
    let root = TempDir::new().expect("temporary directory");
    let outside = root.path().join("outside");
    fs::write(&outside, CONTENT).expect("write the target");
    set_mode(&outside, READABLE_BY_ALL);
    let dir = prepared(&root.path().join("data"));
    let database = dir.path().join(DATABASE_FILE);
    std::os::unix::fs::symlink(&outside, &database).expect("link the database file");

    assert_eq!(
        dir.ensure_database_file().err(),
        Some(DbError::NotARegularFile(IndexFile::Database))
    );
    fs::remove_file(&database).expect("remove the link");
    std::os::unix::fs::symlink(root.path().join("missing"), &database).expect("dangling link");
    assert_eq!(
        dir.ensure_database_file().err(),
        Some(DbError::NotARegularFile(IndexFile::Database))
    );
    assert!(!root.path().join("missing").exists());
    assert_eq!(mode_of(&outside), READABLE_BY_ALL);
}

#[cfg(unix)]
#[test]
fn tightens_index_files_without_opening_them() {
    let root = TempDir::new().expect("temporary directory");
    let dir = prepared(root.path());
    let files = [
        ("index.db", IndexFile::Database, READABLE_BY_ALL),
        ("index.db-wal", IndexFile::Wal, NO_ACCESS),
        ("index.db-shm", IndexFile::SharedMemory, READABLE_BY_ALL),
        ("index.db-journal", IndexFile::Journal, READABLE_BY_ALL),
        ("index.db.bak-1", IndexFile::OtherIndexFile, READABLE_BY_ALL),
        ("index.db.new", IndexFile::OtherIndexFile, NO_ACCESS),
        (
            "index.db.bak-2",
            IndexFile::OtherIndexFile,
            SET_USER_ID_FILE,
        ),
    ];
    for (name, _, mode) in files {
        let path = dir.path().join(name);
        fs::write(&path, CONTENT).expect("write an index file");
        set_mode(&path, mode);
    }

    let repairs = dir.tighten_index_file_modes().expect("tighten the modes");

    assert_eq!(repairs.len(), files.len());
    for (name, file, mode) in files {
        assert_eq!(mode_of(&dir.path().join(name)), OWNER_ONLY_FILE, "{name}");
        let repair = ModeRepair {
            file,
            previous_mode: mode,
        };
        assert!(repairs.contains(&repair), "{name}");
    }
}

#[cfg(unix)]
#[test]
fn leaves_links_among_index_files_alone() {
    let root = TempDir::new().expect("temporary directory");
    let outside = root.path().join("outside");
    fs::write(&outside, CONTENT).expect("write the target");
    set_mode(&outside, READABLE_BY_ALL);
    let dir = prepared(&root.path().join("data"));
    std::os::unix::fs::symlink(&outside, dir.path().join("index.db.bak-x")).expect("link");

    let repairs = dir.tighten_index_file_modes().expect("tighten the modes");

    assert_eq!(repairs, []);
    assert_eq!(mode_of(&outside), READABLE_BY_ALL);
}

#[cfg(unix)]
#[test]
fn leaves_other_files_alone() {
    let root = TempDir::new().expect("temporary directory");
    let dir = prepared(root.path());
    let other = dir.path().join("settings.json");
    fs::write(&other, CONTENT).expect("write another file");
    set_mode(&other, READABLE_BY_ALL);

    let repairs = dir.tighten_index_file_modes().expect("tighten the modes");

    assert_eq!(repairs, []);
    assert_eq!(mode_of(&other), READABLE_BY_ALL);
}

#[cfg(unix)]
#[test]
fn reports_nothing_when_modes_are_right() {
    let root = TempDir::new().expect("temporary directory");
    let path = root.path().join("data");
    let dir = prepared(&path);
    for name in ["index.db", "index.db-wal", "index.db-shm"] {
        let file = dir.path().join(name);
        fs::write(&file, CONTENT).expect("write an index file");
        set_mode(&file, OWNER_ONLY_FILE);
    }

    let (_again, repair) = DataDir::prepare(&path).expect("prepare it again");

    assert_eq!(repair, None);
    assert_eq!(dir.tighten_index_file_modes().expect("check the modes"), []);
}

#[cfg(unix)]
#[test]
fn skips_an_index_file_that_is_gone() {
    let root = TempDir::new().expect("temporary directory");
    let dir = prepared(root.path());

    let repair = tighten_index_file(&dir.path().join("index.db-wal"), IndexFile::Wal);

    assert_eq!(repair, Ok(None));
}

#[cfg(unix)]
#[test]
fn only_a_missing_entry_is_skipped() {
    let gone = io::Error::from(io::ErrorKind::NotFound);
    let refused = io::Error::from(io::ErrorKind::PermissionDenied);

    assert_eq!(skip_if_gone(Ok(()), IndexFile::Wal), Ok(Some(())));
    assert_eq!(skip_if_gone::<()>(Err(gone), IndexFile::Wal), Ok(None));
    assert_eq!(
        skip_if_gone::<()>(Err(refused), IndexFile::Wal),
        Err(DbError::File(
            IndexFile::Wal,
            io::ErrorKind::PermissionDenied
        ))
    );
}

#[cfg(unix)]
#[test]
fn restricts_the_creation_mask_in_a_fresh_process() {
    let root = TempDir::new().expect("temporary directory");
    let before = mode_of_a_new_file(root.path(), "parent-before");

    run_child_without_mask(
        module_path!(),
        "child_restricts_the_creation_mask",
        root.path(),
    );

    // Checks that this test leaves the mask of the test program as it was, which the
    // other mode tests rely on. It says nothing about the child, and an inherited mask
    // that already removes every permission of the group and of others hides a change.
    assert_eq!(mode_of_a_new_file(root.path(), "parent-after"), before);
}

/// Runs only in the process started by the test above, whose creation mask removes
/// nothing until the code under test restricts it.
#[cfg(unix)]
#[test]
#[ignore = "runs only as the child process of another test"]
fn child_restricts_the_creation_mask() {
    let Some(root) = child_dir() else {
        return;
    };
    let open_dir = root.join("before");
    fs::create_dir(&open_dir).expect("create a probe directory");
    assert_eq!(
        mode_of_a_new_file(&open_dir, "file"),
        UNMASKED_FILE,
        "the creation mask is not empty"
    );
    assert_eq!(mode_of(&open_dir), UNMASKED_DIR);

    restrict_umask();

    let closed_dir = root.join("after");
    fs::create_dir(&closed_dir).expect("create a probe directory");
    assert_eq!(mode_of_a_new_file(&closed_dir, "file"), OWNER_ONLY_FILE);
    assert_eq!(mode_of(&closed_dir), OWNER_ONLY_DIR);
}

/// Creates the file `name` in `dir` without an explicit mode, which asks for read and
/// write for everyone, and returns the mode it got.
#[cfg(unix)]
fn mode_of_a_new_file(dir: &Path, name: &str) -> u32 {
    let path = dir.join(name);
    fs::write(&path, CONTENT).expect("write a probe file");
    mode_of(&path)
}
