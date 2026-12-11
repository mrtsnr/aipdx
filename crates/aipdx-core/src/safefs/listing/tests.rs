//! Tests of directory listing, root resolution, file keys and seeking in an opened
//! file, on synthetic trees in temporary directories.

use std::cell::Cell;
use std::fs;
use std::io::{self, Read, Seek, SeekFrom};
use std::os::unix::fs::{MetadataExt, PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use tempfile::TempDir;

use super::super::sys::FileId;
use super::super::tests::{make_fifo, temp_dir};
use super::super::walk::walk;
use super::{DirState, Listing, named_id, open_dir, read_between_looks, resolve_root};
use crate::safefs::{DenyContext, DenyList, FileKey, SafeFs, SafeFsError, SourceKind};

const CONTENT: &[u8] = b"{\"type\":\"user\"}\n";
const SECRET: &[u8] = b"secret-canary-6d1e";
const SESSION: &str = "a.jsonl";
const PROJECT: &str = "-home-user-app";
/// Seconds and nanoseconds of a fixed modification time, and the same time in
/// nanoseconds since the Unix epoch.
const FIXED_SECONDS: u64 = 1_700_000_000;
const FIXED_NANOS: u32 = 123_456_789;
const FIXED_NS: i64 = 1_700_000_000_123_456_789;
/// Names created in an order that is not their byte order.
const UNSORTED: &[&str] = &["m", "B", "z", "d", "Q", "-x", "k", "0", "c", "Y", "e", "_"];
/// Device and inode number of a made-up file identity.
const DEVICE: u64 = 7;
const INODE: u64 = 42;
/// Most times a file is created again while waiting for the clock that stamps birth
/// times to move on; it moves within a few milliseconds.
const MAX_RECREATIONS: u32 = 1 << 20;
/// Directory names that the deny list reserves for files: a certificate, a private
/// key, the prompt history, a backup of the credential file and a key in upper case.
const NAMED_LIKE_SECRETS: &[&str] = &[
    "certs.pem",
    "id_project",
    "history.jsonl",
    ".credentials.json.d",
    "SERVER.KEY",
];
/// Permissions that grant nobody access, ones that let the owner list a directory but
/// not look up the names in it, and ones that give the owner all of it back.
const NO_ACCESS: u32 = 0o000;
const NO_SEARCH: u32 = 0o600;
const OWNER_ONLY: u32 = 0o700;

/// A home directory with a Claude configuration root, a project, secrets and a data
/// directory.
struct Fixture {
    _dir: TempDir,
    home: PathBuf,
    root: PathBuf,
    projects: PathBuf,
    project: PathBuf,
    data: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let dir = temp_dir();
        let home = dir.path().canonicalize().expect("canonical").join("home");
        let root = home.join(".claude");
        let projects = root.join(SourceKind::Transcript.dir());
        let project = projects.join(PROJECT);
        let data = home.join("data");
        for path in [&project, &home.join(".ssh"), &home.join("outside"), &data] {
            fs::create_dir_all(path).expect("directory");
        }
        write(&project.join(SESSION), CONTENT);
        write(&root.join(".credentials.json"), SECRET);
        write(&home.join(".ssh").join("id_ed25519"), SECRET);
        write(&home.join("outside").join("notes.jsonl"), CONTENT);
        Self {
            _dir: dir,
            home,
            root,
            projects,
            project,
            data,
        }
    }

    fn context(&self) -> DenyContext {
        DenyContext {
            home: self.home.clone(),
            claude_config_dirs: vec![self.root.clone()],
            anthropic_config_dir: None,
            data_dirs: vec![self.data.clone()],
        }
    }

    fn gate_with(&self, context: &DenyContext) -> SafeFs {
        let deny = DenyList::new(context).expect("valid context");
        SafeFs::new(std::slice::from_ref(&self.root), deny).expect("valid root")
    }

    fn gate(&self) -> SafeFs {
        self.gate_with(&self.context())
    }

    fn list(&self, dir: &Path) -> Listing {
        self.gate()
            .list_dir(SourceKind::Transcript, dir)
            .expect("listed")
    }

    /// Every component below the temporary directory of the paths, and the name of
    /// that directory: none may show in debug output.
    fn parts_of(&self, paths: &[&Path]) -> Vec<String> {
        let temp = self.home.parent().expect("temporary directory");
        let below = paths
            .iter()
            .flat_map(|path| path.strip_prefix(temp).expect("in the tree").components());
        below
            .map(|part| part.as_os_str())
            .chain(temp.file_name())
            .map(|part| part.to_str().expect("UTF-8").to_owned())
            .collect()
    }
}

fn write(path: &Path, content: &[u8]) {
    fs::write(path, content).expect("fixture file");
}

/// The device and inode number of what a path names, links followed, as the gate
/// shows them.
fn key_of(path: &Path) -> String {
    let meta = fs::metadata(path).expect("metadata");
    format!("{}:{}", meta.dev(), meta.ino())
}

/// The birth time of what a path names, a link not followed.
fn birth_time(path: &Path) -> SystemTime {
    let meta = fs::symlink_metadata(path).expect("metadata");
    meta.created().expect("a birth time")
}

fn fixed_time() -> SystemTime {
    UNIX_EPOCH + Duration::new(FIXED_SECONDS, FIXED_NANOS)
}

fn set_modified(path: &Path, time: SystemTime) {
    let file = fs::OpenOptions::new()
        .write(true)
        .open(path)
        .expect("writable fixture");
    file.set_modified(time).expect("modification time");
}

fn names(listing: &Listing) -> Vec<&str> {
    listing
        .files
        .iter()
        .map(|file| file.name.as_str())
        .collect()
}

/// Replaces `path` with a new file under the same name: the new file exists before
/// the old one goes, so it cannot take over its inode number.
fn replace_file(path: &Path, content: &[u8]) {
    let fresh = path.with_extension("fresh");
    write(&fresh, content);
    fs::rename(&fresh, path).expect("replace");
}

#[test]
fn lists_project_directories_and_transcripts_in_name_order() {
    let fixture = Fixture::new();
    for name in UNSORTED {
        fs::create_dir(fixture.projects.join(name)).expect("directory");
        write(&fixture.project.join(format!("{name}.jsonl")), CONTENT);
    }
    let mut expected_dirs: Vec<String> = UNSORTED.iter().map(|name| (*name).to_owned()).collect();
    expected_dirs.push(PROJECT.to_owned());
    expected_dirs.sort_unstable();
    let mut expected_files: Vec<String> = UNSORTED
        .iter()
        .map(|name| format!("{name}.jsonl"))
        .collect();
    expected_files.push(SESSION.to_owned());
    expected_files.sort_unstable();
    for _ in 0..2 {
        let projects = fixture.list(&fixture.projects);
        assert_eq!(projects.dirs, expected_dirs);
        assert!(projects.files.is_empty());
        let project = fixture.list(&fixture.project);
        assert_eq!(names(&project), expected_files);
        assert!(project.dirs.is_empty());
    }
}

#[test]
fn counts_links_without_following_them() {
    let fixture = Fixture::new();
    let outside = fixture.home.join("outside");
    symlink(&outside, fixture.projects.join("linked-project")).expect("link");
    symlink(
        outside.join("notes.jsonl"),
        fixture.project.join("linked.jsonl"),
    )
    .expect("link");
    symlink(
        fixture.home.join("gone"),
        fixture.project.join("dangling.jsonl"),
    )
    .expect("link");
    symlink(&outside, fixture.project.join("linked-dir")).expect("link");
    let projects = fixture.list(&fixture.projects);
    assert_eq!(projects.dirs, [PROJECT]);
    assert_eq!(projects.links, 1);
    assert_eq!(projects.withheld, 0);
    let project = fixture.list(&fixture.project);
    assert_eq!(names(&project), [SESSION]);
    assert!(project.dirs.is_empty());
    assert_eq!(project.links, 3);
    assert_eq!((project.other, project.vanished, project.denied), (0, 0, 0));
    // The two links named like a transcript, not the one to a directory.
    assert_eq!(project.withheld, 2);
}

#[test]
fn lists_only_names_of_the_kind_closer() {
    let fixture = Fixture::new();
    for name in ["x.json", "notes.txt", ".hidden.jsonl", "a.jsonl.bak"] {
        write(&fixture.project.join(name), CONTENT);
    }
    fs::create_dir(fixture.project.join("tool-results")).expect("directory");
    let listing = fixture.list(&fixture.project);
    assert_eq!(names(&listing), [SESSION]);
    assert_eq!(listing.dirs, ["tool-results"]);
    assert_eq!(listing.other, 4);
    assert_eq!(listing.withheld, 0);
}

#[test]
fn counts_denied_entries_without_naming_them() {
    let fixture = Fixture::new();
    // A secret store placed in the transcript directory, a name denied anywhere and a
    // hard link to the credential file under a transcript name.
    let store = fixture.projects.join("anthropic");
    fs::create_dir(&store).expect("directory");
    write(&fixture.project.join("history.jsonl"), SECRET);
    fs::hard_link(
        fixture.root.join(".credentials.json"),
        fixture.project.join("copy.jsonl"),
    )
    .expect("hard link");
    let mut context = fixture.context();
    context.anthropic_config_dir = Some(store);
    let gate = fixture.gate_with(&context);
    let projects = gate
        .list_dir(SourceKind::Transcript, &fixture.projects)
        .expect("listed");
    assert_eq!(projects.dirs, [PROJECT]);
    assert_eq!(projects.denied, 1);
    assert_eq!(projects.withheld, 0);
    let project = gate
        .list_dir(SourceKind::Transcript, &fixture.project)
        .expect("listed");
    assert_eq!(names(&project), [SESSION]);
    assert_eq!(project.denied, 2);
    assert_eq!(project.withheld, 2);
}

#[test]
fn counts_the_entries_named_like_a_source_that_it_does_not_return() {
    let fixture = Fixture::new();
    let outside = fixture.home.join("outside");
    // A directory named like a source comes back by name, a file of another name with
    // a second name is another file, and a file named like a source with a second
    // name is refused.
    fs::create_dir(fixture.project.join("dir.jsonl")).expect("directory");
    write(&outside.join("notes.txt"), CONTENT);
    fs::hard_link(outside.join("notes.txt"), fixture.project.join("notes.txt")).expect("link");
    fs::hard_link(
        outside.join("notes.jsonl"),
        fixture.project.join("twin.jsonl"),
    )
    .expect("link");
    let project = fixture.list(&fixture.project);
    assert_eq!(names(&project), [SESSION]);
    assert_eq!(project.dirs, ["dir.jsonl"]);
    assert_eq!((project.other, project.denied, project.withheld), (1, 1, 1));
    // A denied directory named like a source.
    let store = fixture.projects.join("keys.jsonl");
    fs::create_dir(&store).expect("directory");
    let mut context = fixture.context();
    context.anthropic_config_dir = Some(store);
    let projects = fixture
        .gate_with(&context)
        .list_dir(SourceKind::Transcript, &fixture.projects)
        .expect("listed");
    assert_eq!(projects.dirs, [PROJECT]);
    assert_eq!((projects.denied, projects.withheld), (1, 1));
}

#[test]
fn counts_a_named_pipe_named_like_a_source_as_withheld() {
    let fixture = Fixture::new();
    // Both pipes are other entries; only the one named like a source is held back. The
    // listing looks at the entries without opening them, so no pipe blocks it.
    make_fifo(&fixture.project.join("pipe.jsonl"));
    make_fifo(&fixture.project.join("pipe"));
    let project = fixture.list(&fixture.project);
    assert_eq!(names(&project), [SESSION]);
    assert!(project.dirs.is_empty());
    assert_eq!((project.other, project.withheld), (2, 1));
}

#[test]
fn reports_the_identity_of_the_listed_directory() {
    let fixture = Fixture::new();
    let alias = fixture.projects.join("alias");
    symlink(&fixture.project, &alias).expect("link");
    for (dir, real) in [
        (&fixture.projects, &fixture.projects),
        (&fixture.project, &fixture.project),
        (&alias, &fixture.project),
    ] {
        assert_eq!(fixture.list(dir).key.to_string(), key_of(real));
    }
}

#[test]
fn refuses_a_directory_outside_the_transcript_directories() {
    let fixture = Fixture::new();
    let gate = fixture.gate();
    let refused = |dir: &Path| gate.list_dir(SourceKind::Transcript, dir).err();
    for dir in [&fixture.root, &fixture.home, &fixture.home.join("outside")] {
        assert_eq!(refused(dir), Some(SafeFsError::NotAllowed));
    }
    let sibling = fixture.root.join("projects-old");
    fs::create_dir(&sibling).expect("directory");
    assert_eq!(refused(&sibling), Some(SafeFsError::NotAllowed));
    let escapes = fixture.projects.join("..").join("..");
    assert_eq!(refused(&escapes), Some(SafeFsError::InvalidPath));
    assert_eq!(
        refused(Path::new("projects")),
        Some(SafeFsError::InvalidPath)
    );
}

#[test]
fn refuses_a_missing_directory_and_a_file() {
    let fixture = Fixture::new();
    let gate = fixture.gate();
    let refused = |dir: &Path| gate.list_dir(SourceKind::Transcript, dir).err();
    assert_eq!(
        refused(&fixture.projects.join("missing")),
        Some(SafeFsError::NotFound)
    );
    assert_eq!(
        refused(&fixture.project.join(SESSION)),
        Some(SafeFsError::Io(io::ErrorKind::NotADirectory))
    );
}

#[test]
fn refuses_a_project_directory_linked_out_of_the_transcript_directory() {
    let fixture = Fixture::new();
    let out = fixture.projects.join("out");
    symlink(fixture.home.join("outside"), &out).expect("link");
    assert_eq!(
        fixture.gate().list_dir(SourceKind::Transcript, &out).err(),
        Some(SafeFsError::NotAllowed)
    );
    // A link that stays inside is followed.
    let alias = fixture.projects.join("alias");
    symlink(&fixture.project, &alias).expect("link");
    assert_eq!(names(&fixture.list(&alias)), [SESSION]);
}

#[test]
fn refuses_a_project_directory_linked_into_a_denied_location() {
    let fixture = Fixture::new();
    let keys = fixture.projects.join("keys");
    symlink(fixture.home.join(".ssh"), &keys).expect("link");
    let gate = fixture.gate();
    assert_eq!(
        gate.list_dir(SourceKind::Transcript, &keys).err(),
        Some(SafeFsError::Denied)
    );
    let projects = gate
        .list_dir(SourceKind::Transcript, &fixture.projects)
        .expect("listed");
    assert_eq!(projects.dirs, [PROJECT]);
    assert_eq!(projects.links, 1);
}

#[test]
fn refuses_a_denied_directory_inside_the_transcript_directory_also_through_a_link() {
    let fixture = Fixture::new();
    let store = fixture.projects.join("anthropic");
    fs::create_dir(&store).expect("directory");
    write(&store.join(SESSION), CONTENT);
    let alias = fixture.projects.join("alias");
    symlink(&store, &alias).expect("link");
    let mut context = fixture.context();
    context.anthropic_config_dir = Some(store.clone());
    let gate = fixture.gate_with(&context);
    for dir in [&store, &alias] {
        assert_eq!(
            gate.list_dir(SourceKind::Transcript, dir).err(),
            Some(SafeFsError::Denied)
        );
    }
}

#[test]
fn refuses_a_directory_swapped_after_the_resolution() {
    let fixture = Fixture::new();
    let gate = fixture.gate();
    let patterns = gate.deny.resolve();
    let walked = || {
        walk(&fixture.project, |location, hop| {
            patterns.denies_hop(location, hop)
        })
        .expect("resolves")
    };
    let moved = fixture.projects.join("moved");
    // The directory replaced by a link to another one.
    let stale = walked();
    fs::rename(&fixture.project, &moved).expect("move away");
    symlink(fixture.home.join(".ssh"), &fixture.project).expect("link");
    assert_eq!(open_dir(&stale).err(), Some(SafeFsError::Changed));
    fs::remove_file(&fixture.project).expect("remove the link");
    // The directory replaced by another directory under the same name.
    fs::rename(&moved, &fixture.project).expect("move back");
    let stale = walked();
    fs::rename(&fixture.project, &moved).expect("move away");
    fs::create_dir(&fixture.project).expect("another directory");
    assert_eq!(open_dir(&stale).err(), Some(SafeFsError::Changed));
    // A directory on the way replaced by a link to a tree of the same shape.
    let stale = walked();
    let copy = fixture.home.join("outside").join("projects");
    fs::create_dir_all(copy.join(PROJECT)).expect("directories");
    fs::rename(&fixture.projects, fixture.root.join("projects-old")).expect("move away");
    symlink(&copy, &fixture.projects).expect("link");
    assert_eq!(open_dir(&stale).err(), Some(SafeFsError::Changed));
}

#[test]
fn reports_identity_size_and_time_of_a_listed_file() {
    let fixture = Fixture::new();
    let path = fixture.project.join(SESSION);
    set_modified(&path, fixed_time());
    let listing = fixture.list(&fixture.project);
    let [listed] = listing.files.as_slice() else {
        panic!("one file");
    };
    assert_eq!(listed.key.to_string(), key_of(&path));
    assert_eq!(listed.len, u64::try_from(CONTENT.len()).expect("small"));
    assert_eq!(listed.modified_ns, Some(FIXED_NS));
}

#[test]
fn stops_at_the_entry_limit_and_says_so() {
    const MORE: usize = 4;
    const LIMIT: usize = 3;
    let fixture = Fixture::new();
    for index in 0..MORE {
        write(&fixture.project.join(format!("{index}.jsonl")), CONTENT);
    }
    let entries = MORE + 1;
    let gate = fixture.gate();
    let list = |limit| {
        gate.list_bounded(SourceKind::Transcript, &fixture.project, limit)
            .expect("listed")
    };
    let cut = list(LIMIT);
    assert!(cut.truncated);
    assert_eq!(cut.files.len(), LIMIT);
    let whole = list(entries);
    assert!(!whole.truncated);
    assert_eq!(whole.files.len(), entries);
}

#[cfg(target_os = "linux")]
#[test]
fn counts_names_that_are_not_utf8() {
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt;

    let fixture = Fixture::new();
    write(
        &fixture.project.join(OsStr::from_bytes(b"\xff.jsonl")),
        CONTENT,
    );
    fs::create_dir(fixture.projects.join(OsStr::from_bytes(b"\xfe"))).expect("directory");
    let project = fixture.list(&fixture.project);
    assert_eq!(names(&project), [SESSION]);
    assert_eq!(project.non_utf8, 1);
    let projects = fixture.list(&fixture.projects);
    assert_eq!(projects.dirs, [PROJECT]);
    assert_eq!(projects.non_utf8, 1);
}

#[test]
fn resolves_a_root_and_its_transcript_directory() {
    let fixture = Fixture::new();
    let resolved = resolve_root(&fixture.root).expect("resolved");
    assert_eq!(resolved.real_path, fixture.root);
    assert!(!resolved.is_link);
    assert_eq!(resolved.key.to_string(), key_of(&fixture.root));
    let DirState::Present { key, is_link } = resolved.transcript_dir else {
        panic!("a transcript directory");
    };
    assert_eq!(key.to_string(), key_of(&fixture.projects));
    assert!(!is_link);
}

#[test]
fn resolves_a_linked_root_and_its_transcript_directory() {
    let fixture = Fixture::new();
    let elsewhere = fixture.home.join("elsewhere");
    let real_root = elsewhere.join("claude");
    let store = elsewhere.join("store");
    fs::create_dir_all(&real_root).expect("directory");
    fs::create_dir_all(store.join(PROJECT)).expect("directory");
    write(&store.join(PROJECT).join(SESSION), CONTENT);
    symlink(&store, real_root.join(SourceKind::Transcript.dir())).expect("link");
    let linked = fixture.home.join(".claude-linked");
    symlink(&real_root, &linked).expect("link");
    let resolved = resolve_root(&linked).expect("resolved");
    assert_eq!(resolved.real_path, real_root);
    assert!(resolved.is_link);
    assert_eq!(resolved.key.to_string(), key_of(&real_root));
    let DirState::Present { key, is_link } = &resolved.transcript_dir else {
        panic!("a transcript directory");
    };
    assert_eq!(key.to_string(), key_of(&store));
    assert!(is_link);
    // A gate built from the real path lists through the linked transcript directory.
    let deny = DenyList::new(&fixture.context()).expect("valid context");
    let gate = SafeFs::new(std::slice::from_ref(&resolved.real_path), deny).expect("valid root");
    let projects = real_root.join(SourceKind::Transcript.dir());
    let listing = gate
        .list_dir(SourceKind::Transcript, &projects.join(PROJECT))
        .expect("listed");
    assert_eq!(names(&listing), [SESSION]);
}

#[test]
fn reports_a_missing_or_unusable_transcript_directory() {
    let fixture = Fixture::new();
    let root = fixture.home.join("bare");
    fs::create_dir(&root).expect("directory");
    let transcript_dir = || resolve_root(&root).expect("resolved").transcript_dir;
    assert_eq!(transcript_dir(), DirState::Missing);
    let projects = root.join(SourceKind::Transcript.dir());
    symlink(fixture.home.join("gone"), &projects).expect("link");
    assert_eq!(
        transcript_dir(),
        DirState::Unavailable(SafeFsError::NotFound)
    );
    fs::remove_file(&projects).expect("remove the link");
    write(&projects, CONTENT);
    assert_eq!(
        transcript_dir(),
        DirState::Unavailable(SafeFsError::Io(io::ErrorKind::NotADirectory))
    );
}

#[test]
fn reports_a_transcript_directory_it_may_not_look_up_where_permissions_apply() {
    let fixture = Fixture::new();
    // The root can be listed but the names in it cannot be looked up.
    fs::set_permissions(&fixture.root, fs::Permissions::from_mode(NO_SEARCH)).expect("chmod");
    let applies = fs::symlink_metadata(&fixture.projects).is_err();
    let result = resolve_root(&fixture.root).map(|root| root.transcript_dir);
    fs::set_permissions(&fixture.root, fs::Permissions::from_mode(OWNER_ONLY)).expect("chmod back");
    if applies {
        assert_eq!(
            result,
            Ok(DirState::Unavailable(SafeFsError::PermissionDenied))
        );
    }
}

#[test]
fn refuses_a_root_that_is_a_file() {
    let fixture = Fixture::new();
    let refused = |path: &Path| resolve_root(path).err();
    let file = fixture.home.join("outside").join("notes.jsonl");
    assert_eq!(
        refused(&file),
        Some(SafeFsError::Io(io::ErrorKind::NotADirectory))
    );
    let to_file = fixture.home.join("to-file");
    symlink(&file, &to_file).expect("link");
    assert_eq!(
        refused(&to_file),
        Some(SafeFsError::Io(io::ErrorKind::NotADirectory))
    );
}

#[test]
fn refuses_roots_that_are_missing_malformed_or_cyclic() {
    let fixture = Fixture::new();
    let refused = |path: &Path| resolve_root(path).err();
    assert_eq!(
        refused(&fixture.home.join("missing")),
        Some(SafeFsError::NotFound)
    );
    let dangling = fixture.home.join("dangling");
    symlink(fixture.home.join("gone"), &dangling).expect("link");
    assert_eq!(refused(&dangling), Some(SafeFsError::NotFound));
    let cycle = fixture.home.join("cycle");
    symlink(&cycle, &cycle).expect("link");
    assert_eq!(refused(&cycle), Some(SafeFsError::SymlinkLoop));
    assert_eq!(
        refused(Path::new(".claude")),
        Some(SafeFsError::InvalidPath)
    );
    let parent = fixture.root.join("..").join(".claude");
    assert_eq!(refused(&parent), Some(SafeFsError::InvalidPath));
}

#[test]
fn refuses_a_root_it_may_not_enter_where_permissions_apply() {
    let fixture = Fixture::new();
    let locked = fixture.home.join("locked");
    let root = locked.join("claude");
    fs::create_dir_all(&root).expect("directory");
    fs::set_permissions(&locked, fs::Permissions::from_mode(NO_ACCESS)).expect("chmod");
    let applies = fs::read_dir(&locked).is_err();
    let result = resolve_root(&root).err();
    fs::set_permissions(&locked, fs::Permissions::from_mode(OWNER_ONLY)).expect("chmod back");
    if applies {
        assert_eq!(result, Some(SafeFsError::PermissionDenied));
    }
}

#[cfg(target_os = "linux")]
#[test]
fn refuses_a_root_whose_real_path_is_not_utf8() {
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt;

    let fixture = Fixture::new();
    let real = fixture.home.join(OsStr::from_bytes(b"\xff"));
    fs::create_dir_all(real.join(SourceKind::Transcript.dir())).expect("directories");
    let linked = fixture.home.join("linked");
    symlink(&real, &linked).expect("link");
    assert_eq!(resolve_root(&linked).err(), Some(SafeFsError::NonUtf8Path));
}

#[cfg(target_os = "linux")]
#[test]
fn refuses_a_root_whose_real_path_is_too_long() {
    /// Longest path and longest path component the gate accepts, in bytes.
    const MAX_PATH: usize = 4096;
    const MAX_NAME: usize = 255;
    let fixture = Fixture::new();
    // Each directory is made through a short link to the one before it, so every path
    // given stays short while the real path grows past the longest accepted path.
    let name = "d".repeat(MAX_NAME);
    let mut real_len = fixture.home.as_os_str().len();
    let mut given = fixture.home.clone();
    let mut target = PathBuf::new();
    let mut step = 0;
    while real_len <= MAX_PATH {
        fs::create_dir(given.join(&name)).expect("directory");
        target.push(&name);
        given = fixture.home.join(format!("step-{step}"));
        symlink(&target, &given).expect("link");
        target = PathBuf::from(format!("step-{step}"));
        real_len += name.len() + 1;
        step += 1;
    }
    assert_eq!(resolve_root(&given).err(), Some(SafeFsError::PathTooLong));
}

#[test]
fn opened_file_seeks_and_reads_from_an_offset() {
    const TEXT: &[u8] = b"0123456789\n";
    let fixture = Fixture::new();
    let path = fixture.project.join(SESSION);
    write(&path, TEXT);
    let mut opened = fixture.gate().open(&path).expect("allowed");
    let len = opened.len();
    let mut two = [0; 2];
    assert_eq!(opened.seek(SeekFrom::Start(3)).expect("seek"), 3);
    opened.read_exact(&mut two).expect("read");
    assert_eq!(&two, b"34");
    assert_eq!(opened.seek(SeekFrom::Current(-1)).expect("seek"), 4);
    assert_eq!(opened.stream_position().expect("position"), 4);
    assert_eq!(opened.seek(SeekFrom::End(-2)).expect("seek"), len - 2);
    let mut rest = Vec::new();
    opened.read_to_end(&mut rest).expect("read");
    assert_eq!(rest, b"9\n");
    assert_eq!(
        opened.seek(SeekFrom::Start(len + 1)).expect("seek"),
        len + 1
    );
    assert_eq!(opened.read(&mut two).expect("read"), 0);
    let before_start = opened.seek(SeekFrom::Current(-i64::try_from(len + 2).expect("small")));
    assert_eq!(
        before_start.map_err(|error| error.kind()),
        Err(io::ErrorKind::InvalidInput)
    );
    // A seek through a shared reference moves the one position all reads share.
    let mut shared = &opened;
    assert_eq!(shared.seek(SeekFrom::Start(1)).expect("seek"), 1);
    opened.read_exact(&mut two).expect("read");
    assert_eq!(&two, b"12");
    assert_eq!(
        fs::read_to_string(&path).ok().as_deref(),
        Some("0123456789\n")
    );
}

#[test]
fn opened_file_reports_its_key_and_modification_time() {
    let fixture = Fixture::new();
    let path = fixture.project.join(SESSION);
    set_modified(&path, fixed_time());
    let gate = fixture.gate();
    let opened = gate.open(&path).expect("allowed");
    assert_eq!(opened.key().to_string(), key_of(&path));
    assert_eq!(opened.modified_ns(), Some(FIXED_NS));
    let listing = fixture.list(&fixture.project);
    assert_eq!(
        listing.files.first().map(|file| file.key),
        Some(opened.key())
    );
    set_modified(&path, UNIX_EPOCH - Duration::from_secs(1));
    assert_eq!(gate.open(&path).expect("allowed").modified_ns(), None);
}

#[test]
fn a_name_that_leads_elsewhere_since_the_listing_opens_with_another_key() {
    let fixture = Fixture::new();
    let gate = fixture.gate();
    let path = fixture.project.join(SESSION);
    let listed = |gate: &SafeFs| -> FileKey {
        let listing = gate
            .list_dir(SourceKind::Transcript, &fixture.project)
            .expect("listed");
        listing.files.first().expect("one file").key
    };
    let key = listed(&gate);
    assert_eq!(gate.open(&path).expect("allowed").key(), key);
    replace_file(&path, CONTENT);
    let replaced = gate.open(&path).expect("allowed");
    assert_ne!(replaced.key(), key);
    // Now a link to a transcript elsewhere, which the gate follows.
    let key = listed(&gate);
    let link = fixture.project.join("link.fresh");
    symlink(fixture.home.join("outside").join("notes.jsonl"), &link).expect("link");
    fs::rename(&link, &path).expect("replace with a link");
    let linked = gate.open(&path).expect("a linked transcript");
    assert!(linked.via_symlink());
    assert_ne!(linked.key(), key);
}

#[test]
fn listing_and_root_types_print_no_path() {
    let fixture = Fixture::new();
    let listing = fixture.list(&fixture.project);
    let resolved = resolve_root(&fixture.root).expect("resolved");
    let file = listing.files.first().expect("one file");
    let parts = fixture.parts_of(&[&fixture.project.join(SESSION)]);
    let shown = [
        format!("{listing:?}"),
        format!("{listing:#?}"),
        format!("{file:?}"),
        format!("{file:#?}"),
        format!("{resolved:?}"),
        format!("{resolved:#?}"),
        format!("{} {:?}", file.key, file.key),
    ];
    for text in &shown {
        for part in &parts {
            assert!(!text.contains(part.as_str()), "{part} in: {text}");
        }
    }
    assert_eq!(
        format!("{:?}", file.key),
        key_of(&fixture.project.join(SESSION))
    );
}

#[test]
fn lists_through_a_transcript_directory_that_is_a_link() {
    let fixture = Fixture::new();
    let store = fixture.home.join("store");
    fs::rename(&fixture.projects, &store).expect("move away");
    symlink(&store, &fixture.projects).expect("link");
    assert_eq!(fixture.list(&fixture.projects).dirs, [PROJECT]);
    assert_eq!(names(&fixture.list(&fixture.project)), [SESSION]);
}

#[test]
fn judges_a_linked_transcript_directory_by_the_denied_directories_only() {
    let fixture = Fixture::new();
    let gate = fixture.gate();
    let list = |dir: &Path| gate.list_dir(SourceKind::Transcript, dir);
    // The transcript directory lives in a directory named like a certificate.
    let store = fixture.home.join("store.pem");
    fs::rename(&fixture.projects, &store).expect("move away");
    symlink(&store, &fixture.projects).expect("link");
    assert_eq!(list(&fixture.projects).expect("listed").dirs, [PROJECT]);
    assert_eq!(names(&list(&fixture.project).expect("listed")), [SESSION]);
    assert!(gate.open(&fixture.project.join(SESSION)).is_ok());
    // A link into a denied directory, or below one, is still refused.
    let ssh = fixture.home.join(".ssh");
    let below = ssh.join("store");
    fs::create_dir_all(below.join(PROJECT)).expect("directories");
    fs::create_dir(ssh.join(PROJECT)).expect("directory");
    for target in [&ssh, &below] {
        fs::remove_file(&fixture.projects).expect("remove the link");
        symlink(target, &fixture.projects).expect("link");
        for dir in [&fixture.projects, &fixture.project] {
            assert_eq!(
                list(dir).err(),
                Some(SafeFsError::Denied),
                "{}",
                dir.display()
            );
        }
    }
}

#[test]
fn refuses_a_denied_directory_alike_whether_or_not_it_exists() {
    let fixture = Fixture::new();
    let store = fixture.projects.join("anthropic");
    let mut context = fixture.context();
    context.anthropic_config_dir = Some(store.clone());
    let gate = fixture.gate_with(&context);
    let below = store.join(PROJECT);
    let refused = || [&store, &below].map(|dir| gate.list_dir(SourceKind::Transcript, dir).err());
    let missing = refused();
    fs::create_dir_all(&below).expect("directories");
    assert_eq!(missing, [Some(SafeFsError::Denied); 2]);
    assert_eq!(refused(), missing);
}

#[test]
fn refuses_a_directory_outside_the_transcript_directories_alike_whether_or_not_it_exists() {
    let fixture = Fixture::new();
    let gate = fixture.gate();
    let ssh = fixture.home.join(".ssh");
    let dirs = [
        fixture.home.join("later"),
        fixture.root.join("later"),
        fixture.root.join("projects-later"),
        ssh.join("later"),
    ];
    let refused = || {
        dirs.each_ref()
            .map(|dir| gate.list_dir(SourceKind::Transcript, dir).err())
    };
    let missing = refused();
    for dir in &dirs {
        fs::create_dir(dir).expect("directory");
    }
    assert_eq!(missing, [Some(SafeFsError::NotAllowed); 4]);
    assert_eq!(refused(), missing);
    assert_eq!(
        gate.list_dir(SourceKind::Transcript, &ssh).err(),
        Some(SafeFsError::NotAllowed)
    );
}

#[test]
fn counts_hard_linked_transcripts_without_naming_them() {
    let fixture = Fixture::new();
    let path = fixture.project.join(SESSION);
    let second = fixture.project.join("b.jsonl");
    fs::hard_link(&path, &second).expect("hard link");
    let outside = fixture.home.join("outside").join("notes.jsonl");
    fs::hard_link(&outside, fixture.project.join("c.jsonl")).expect("hard link");
    let listing = fixture.list(&fixture.project);
    assert!(listing.files.is_empty());
    assert_eq!((listing.denied, listing.other, listing.vanished), (3, 0, 0));
    assert_eq!(
        fixture.gate().open(&path).err(),
        Some(SafeFsError::MultipleLinks)
    );
    // With one name left, the file is listed again.
    fs::remove_file(&second).expect("remove");
    let listing = fixture.list(&fixture.project);
    assert_eq!(names(&listing), [SESSION]);
    assert_eq!(listing.denied, 1);
}

#[test]
fn recognises_a_replaced_credential_file_kept_under_a_transcript_name() {
    let fixture = Fixture::new();
    let gate = fixture.gate();
    let credentials = fixture.root.join(".credentials.json");
    let copy = fixture.project.join("copy.jsonl");
    let list = || {
        gate.list_dir(SourceKind::Transcript, &fixture.project)
            .expect("listed")
    };
    // A refresh writes a new credential file in place of the old one; a hard link
    // made meanwhile keeps the replaced file alive under its second name.
    replace_file(&credentials, SECRET);
    fs::hard_link(&credentials, &copy).expect("hard link");
    assert_eq!(list().denied, 1);
    replace_file(&credentials, SECRET);
    let listing = list();
    assert_eq!(names(&listing), [SESSION]);
    assert_eq!(listing.denied, 1);
}

#[test]
fn keys_with_the_same_numbers_differ_by_birth_time() {
    let key = |born| FileKey::of(FileId::made_up(DEVICE, INODE, born));
    let born = Some(fixed_time());
    let later = Some(fixed_time() + Duration::from_nanos(1));
    assert_eq!(key(born), key(born));
    assert_ne!(key(born), key(later));
    assert_ne!(key(born), key(None));
    assert_eq!(key(None), key(None));
    assert_eq!(key(born).to_string(), format!("{DEVICE}:{INODE}"));
    assert_eq!(key(later).to_string(), key(None).to_string());
}

#[test]
fn a_file_created_again_under_the_same_name_opens_with_another_key() {
    let fixture = Fixture::new();
    let gate = fixture.gate();
    let path = fixture.project.join(SESSION);
    let listing = gate
        .list_dir(SourceKind::Transcript, &fixture.project)
        .expect("listed");
    let listed = listing.files.first().expect("one file").key;
    let born = birth_time(&path);
    // Two files created within one tick of the clock share a birth time, and the
    // second may take over the inode number of the first; so the file is created
    // again until its birth time differs.
    let recreated = (0..MAX_RECREATIONS).any(|_| {
        fs::remove_file(&path).expect("remove");
        write(&path, CONTENT);
        birth_time(&path) != born
    });
    assert!(recreated, "the birth time never changed");
    assert_ne!(gate.open(&path).expect("allowed").key(), listed);
}

#[test]
fn keeps_what_it_read_by_path_only_when_the_directory_stayed_in_place() {
    let fixture = Fixture::new();
    let checked = named_id(&fixture.project).expect("identity");
    let other = named_id(&fixture.home).expect("identity");
    // Scripted looks: how many were taken and whether the reading ran.
    let scripted = |answers: [FileId; 2]| {
        let looks = Cell::new(0);
        let reads = Cell::new(0);
        let look = || {
            let index = looks.get();
            looks.set(index + 1);
            Ok(answers[index])
        };
        let result = read_between_looks(checked, look, || {
            reads.set(reads.get() + 1);
            Ok(())
        });
        (result, looks.get(), reads.get())
    };
    assert_eq!(scripted([checked, checked]), (Ok(()), 2, 1));
    assert_eq!(
        scripted([other, checked]),
        (Err(SafeFsError::Changed), 1, 0)
    );
    assert_eq!(
        scripted([checked, other]),
        (Err(SafeFsError::Changed), 2, 1)
    );
    // Real looks at a path swapped while it is read.
    let moved = fixture.projects.join("moved");
    let read_while = |swap: &dyn Fn()| {
        read_between_looks(
            checked,
            || named_id(&fixture.project),
            || {
                swap();
                Ok(())
            },
        )
    };
    let move_away = || fs::rename(&fixture.project, &moved).expect("move away");
    let move_back = || fs::rename(&moved, &fixture.project).expect("move back");
    assert_eq!(read_while(&|| ()), Ok(()));
    assert_eq!(
        read_while(&|| {
            move_away();
            fs::create_dir(&fixture.project).expect("another directory");
        }),
        Err(SafeFsError::Changed)
    );
    fs::remove_dir(&fixture.project).expect("remove");
    move_back();
    assert_eq!(
        read_while(&|| {
            move_away();
            symlink(&moved, &fixture.project).expect("link to the same directory");
        }),
        Err(SafeFsError::Changed)
    );
    fs::remove_file(&fixture.project).expect("remove the link");
    move_back();
    assert_eq!(read_while(&move_away), Err(SafeFsError::Changed));
}

#[test]
fn every_directory_a_listing_returns_can_be_listed() {
    let fixture = Fixture::new();
    for name in NAMED_LIKE_SECRETS {
        let dir = fixture.projects.join(name);
        fs::create_dir_all(dir.join(name)).expect("directories");
        write(&dir.join(SESSION), CONTENT);
    }
    let gate = fixture.gate();
    let mut pending = vec![fixture.projects.clone()];
    let mut listed = 0;
    while let Some(dir) = pending.pop() {
        let listing = gate
            .list_dir(SourceKind::Transcript, &dir)
            .unwrap_or_else(|error| panic!("{}: {error:?}", dir.display()));
        assert_eq!(listing.denied, 0, "{}", dir.display());
        pending.extend(listing.dirs.iter().map(|name| dir.join(name)));
        listed += 1;
    }
    // The transcript directory, the project, and each named directory with the one
    // inside it.
    assert_eq!(listed, 2 + 2 * NAMED_LIKE_SECRETS.len());
    for name in NAMED_LIKE_SECRETS {
        let dir = fixture.projects.join(name);
        let listing = fixture.list(&dir);
        assert_eq!(names(&listing), [SESSION]);
        let key = listing.files.first().expect("one file").key;
        assert_eq!(gate.open(&dir.join(SESSION)).expect("allowed").key(), key);
    }
}

#[test]
fn judges_files_and_links_by_their_names_in_a_directory_named_like_a_secret() {
    let fixture = Fixture::new();
    let gate = fixture.gate();
    let dir = fixture.projects.join("certs.pem");
    fs::create_dir(&dir).expect("directory");
    let secrets = ["certs.pem", "id_rsa", "history.jsonl"];
    for name in secrets {
        write(&dir.join(name), SECRET);
    }
    let listing = fixture.list(&dir);
    assert!(listing.files.is_empty());
    assert_eq!((listing.denied, listing.other), (1, 2));
    for name in secrets {
        let path = dir.join(name);
        assert_eq!(gate.open(&path).err(), Some(SafeFsError::Denied), "{name}");
        assert_eq!(
            gate.list_dir(SourceKind::Transcript, &path).err(),
            Some(SafeFsError::Io(io::ErrorKind::NotADirectory)),
            "{name}"
        );
    }
    // A plain name that links to a file of a denied name is refused at its end.
    let plain = fixture.project.join("b.jsonl");
    symlink(dir.join("history.jsonl"), &plain).expect("link");
    assert_eq!(gate.open(&plain).err(), Some(SafeFsError::Denied));
    // A link in the last place of a requested directory is judged by its own name.
    let link = fixture.projects.join("id_link");
    symlink(&fixture.project, &link).expect("link");
    assert_eq!(
        gate.list_dir(SourceKind::Transcript, &link).err(),
        Some(SafeFsError::Denied)
    );
    let projects = fixture.list(&fixture.projects);
    assert_eq!(projects.dirs, [PROJECT, "certs.pem"]);
    assert_eq!((projects.links, projects.denied), (1, 0));
}

#[cfg(target_os = "linux")]
#[test]
fn reads_the_opened_directory_after_its_path_was_swapped() {
    let fixture = Fixture::new();
    let patterns = fixture.gate().deny.resolve();
    let walked = walk(&fixture.project, |location, hop| {
        patterns.denies_hop(location, hop)
    })
    .expect("resolves");
    let (handle, _) = open_dir(&walked).expect("opened");
    // Another directory with another transcript takes the name after the opening.
    fs::rename(&fixture.project, fixture.projects.join("moved")).expect("move away");
    fs::create_dir(&fixture.project).expect("another directory");
    write(&fixture.project.join("b.jsonl"), CONTENT);
    let entries = super::super::sys::read_dir(&handle, &walked.path).expect("read");
    let names: Vec<String> = entries
        .map(|entry| {
            entry
                .expect("entry")
                .file_name()
                .into_string()
                .expect("UTF-8")
        })
        .collect();
    assert_eq!(names, [SESSION]);
}

#[cfg(target_os = "linux")]
#[test]
fn lists_the_opened_directory_and_its_key_after_its_path_was_swapped() {
    let fixture = Fixture::new();
    let gate = fixture.gate();
    let checked = key_of(&fixture.project);
    let opened = gate
        .open_listed_dir(SourceKind::Transcript, &fixture.project)
        .expect("opened");
    // Another directory with another transcript takes the name after the opening.
    fs::rename(&fixture.project, fixture.projects.join("moved")).expect("move away");
    fs::create_dir(&fixture.project).expect("another directory");
    write(&fixture.project.join("b.jsonl"), CONTENT);
    assert_ne!(key_of(&fixture.project), checked);
    let listing = gate
        .list_opened(SourceKind::Transcript, opened, super::MAX_LIST_ENTRIES)
        .expect("listed");
    assert_eq!(names(&listing), [SESSION]);
    assert_eq!(listing.key.to_string(), checked);
}
