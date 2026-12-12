//! Tests of the file-opening gate on synthetic trees in temporary directories.

use std::env;
use std::ffi::OsStr;
use std::fs::{self, File};
use std::io::{self, IoSliceMut, Read};
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use tempfile::TempDir;

use super::deny::{Limits, SYSTEM_DIRS, same_location};
use super::sys::{self, FileId};
use super::walk::{MAX_STEPS, Walked, walk};
use super::{
    DEFAULT_MAX_FILE_BYTES, DenyContext, DenyList, MAX_NAME_BYTES, MAX_PATH_BYTES, OpenedFile,
    SafeFs, SafeFsError, changed_since_resolution, normalize, read_handle,
};

const CONTENT: &[u8] = b"{\"type\":\"user\"}\n";
const SECRET: &[u8] = b"secret-canary-6d1e";
const SESSION: &str = "a.jsonl";
/// Content of a second transcript, so a read of the wrong file shows.
const OTHER_CONTENT: &[u8] = b"{\"type\":\"assistant\",\"message\":\"other\"}\n";
/// Bytes per buffer of the piecewise reads: fewer than any file of the tests holds.
const READ_PIECE: usize = 4;
/// Long enough for a blocked open to show up as a failure instead of a hung test.
const OPEN_TIMEOUT: Duration = Duration::from_secs(5);
/// Where temporary directories go when the one of the environment lies below a
/// location that the deny list always covers, such as `/dev/shm`.
const FALLBACK_TEMP_DIR: &str = "/tmp";
/// Permissions that grant nobody access, and ones that give the owner all of it back.
const NO_ACCESS: u32 = 0o000;
const OWNER_ONLY: u32 = 0o700;

/// A temporary directory that no location of the deny list covers: below one of the
/// system directories, every file of a fixture would be denied.
pub(super) fn temp_dir() -> TempDir {
    let base = [env::temp_dir(), PathBuf::from(FALLBACK_TEMP_DIR)]
        .into_iter()
        .find(|dir| {
            dir.canonicalize()
                .is_ok_and(|real| !SYSTEM_DIRS.iter().any(|system| real.starts_with(system)))
        })
        .expect("a temporary directory outside the system directories");
    tempfile::tempdir_in(base).expect("temporary directory")
}

/// Tells whether this process is refused a file that it has no permission to read.
/// The superuser, and a process allowed to override file permissions, read it
/// anyway: the tests that need the refusal say so in their names and return early
/// there. The probe opens the file directly, not through the gate, so a broken gate
/// cannot make them return early; any other failure of the probe fails the test.
fn permissions_apply(locked: &Path) -> bool {
    match fs::OpenOptions::new().read(true).open(locked) {
        Ok(_) => false,
        Err(error) => {
            assert_eq!(
                error.kind(),
                io::ErrorKind::PermissionDenied,
                "the probe may fail only for lack of permission"
            );
            true
        }
    }
}

/// A home directory with a Claude configuration root, secrets and a data directory.
struct Tree {
    _dir: TempDir,
    home: PathBuf,
    root: PathBuf,
    project: PathBuf,
    data: PathBuf,
}

impl Tree {
    fn new() -> Self {
        let dir = temp_dir();
        let home = dir.path().canonicalize().expect("canonical").join("home");
        let root = home.join(".claude");
        let project = root.join("projects").join("-home-user-app");
        let data = home.join("data");
        for path in [
            &project,
            &root.join("state"),
            &home.join(".ssh"),
            &home.join("outside"),
            &data,
        ] {
            fs::create_dir_all(path).expect("directory");
        }
        let tree = Self {
            _dir: dir,
            home,
            root,
            project,
            data,
        };
        tree.write(&tree.project.join(SESSION), CONTENT);
        tree.write(&tree.root.join(".credentials.json"), SECRET);
        tree.write(&tree.root.join("state").join("run.json"), SECRET);
        tree.write(&tree.home.join(".ssh").join("id_ed25519"), SECRET);
        tree.write(&tree.home.join("outside").join("notes.jsonl"), CONTENT);
        tree.write(&tree.data.join("index.db"), SECRET);
        tree
    }

    fn write(&self, path: &Path, content: &[u8]) {
        fs::write(path, content).expect("fixture file");
    }

    fn context(&self) -> DenyContext {
        DenyContext {
            home: self.home.clone(),
            claude_config_dirs: vec![self.root.clone()],
            anthropic_config_dir: None,
            data_dirs: vec![self.data.clone()],
        }
    }

    fn gate(&self) -> SafeFs {
        SafeFs::new(std::slice::from_ref(&self.root), self.deny()).expect("valid root")
    }

    fn deny(&self) -> DenyList {
        DenyList::new(&self.context()).expect("valid context")
    }

    fn in_project(&self, name: &str) -> PathBuf {
        self.project.join(name)
    }

    fn link(&self, name: &str, target: &Path) -> PathBuf {
        let path = self.in_project(name);
        symlink(target, &path).expect("symbolic link");
        path
    }

    /// Asserts the error kind and that neither the error nor its debug form names
    /// any part of the tree.
    fn assert_refused<T>(&self, result: Result<T, SafeFsError>, expected: SafeFsError) {
        let Err(error) = result else {
            panic!("the gate must refuse");
        };
        assert_eq!(error, expected);
        let shown = format!("{error} {error:?}");
        let home = self.home.to_str().expect("UTF-8 path");
        assert!(
            !shown.contains(home) && !shown.contains(SESSION),
            "path in: {shown}"
        );
    }
}

/// Resolves a path with the deny list of the gate, as `SafeFs::open` does.
fn walk_with(gate: &SafeFs, path: &Path) -> Walked {
    let patterns = gate.deny.resolve();
    walk(path, |location, hop| patterns.denies_hop(location, hop)).expect("resolves")
}

fn read_all(opened: &OpenedFile) -> Vec<u8> {
    let mut content = Vec::new();
    let mut shared = opened;
    shared.read_to_end(&mut content).expect("readable");
    content
}

/// Reads to the end through `read`, a few bytes at a time.
fn by_reads(reader: &mut dyn Read) -> Vec<u8> {
    let mut content = Vec::new();
    let mut piece = [0; READ_PIECE];
    loop {
        let read = reader.read(&mut piece).expect("readable");
        if read == 0 {
            return content;
        }
        content.extend_from_slice(&piece[..read]);
    }
}

/// Reads to the end through `read_vectored`, into two buffers at a time.
fn by_vectored_reads(reader: &mut dyn Read) -> Vec<u8> {
    let mut content = Vec::new();
    loop {
        let (mut first, mut second) = ([0; READ_PIECE], [0; READ_PIECE]);
        let mut buffers = [IoSliceMut::new(&mut first), IoSliceMut::new(&mut second)];
        let read = reader.read_vectored(&mut buffers).expect("readable");
        if read == 0 {
            return content;
        }
        content.extend_from_slice(&[first, second].concat()[..read]);
    }
}

fn to_end(reader: &mut dyn Read) -> Vec<u8> {
    let mut content = Vec::new();
    reader.read_to_end(&mut content).expect("readable");
    content
}

fn to_string(reader: &mut dyn Read) -> Vec<u8> {
    let mut content = String::new();
    reader.read_to_string(&mut content).expect("readable text");
    content.into_bytes()
}

/// Every method of `Read` that the opened file passes on to the file it holds.
const READ_WAYS: [fn(&mut dyn Read) -> Vec<u8>; 4] =
    [by_reads, by_vectored_reads, to_end, to_string];

/// The identity of a file, and the one a file that held its inode number before it
/// had: the same numbers, an earlier birth time.
fn identity_and_earlier_holder(path: &Path) -> (FileId, FileId) {
    let meta = fs::metadata(path).expect("metadata");
    let id = sys::facts(&meta).expect("facts").id;
    let born = id
        .born()
        .expect("the file systems of the tests keep a birth time");
    let (device, inode) = id.number();
    let earlier = born - Duration::from_secs(1);
    (id, FileId::made_up(device, inode, Some(earlier)))
}

pub(super) fn make_fifo(path: &Path) {
    let status = Command::new("mkfifo")
        .arg(path)
        .status()
        .expect("mkfifo runs");
    assert!(status.success());
}

/// Runs an open in a thread so that a blocking open fails the test.
fn open_with_timeout<T: Send + 'static>(
    open: impl FnOnce() -> Result<T, SafeFsError> + Send + 'static,
) -> Result<T, SafeFsError> {
    let (sender, receiver) = mpsc::channel();
    thread::spawn(move || sender.send(open()));
    receiver
        .recv_timeout(OPEN_TIMEOUT)
        .expect("the open must not block")
}

#[test]
fn opens_a_transcript_inside_the_root() {
    let tree = Tree::new();
    let opened = tree
        .gate()
        .open(&tree.in_project(SESSION))
        .expect("allowed");
    assert_eq!(read_all(&opened), CONTENT);
    assert!(!opened.via_symlink());
    assert_eq!(opened.len(), u64::try_from(CONTENT.len()).expect("small"));
    assert_eq!(opened.real_path(), tree.in_project(SESSION));
    let shown = format!("{opened:?}");
    assert!(
        !shown.contains(tree.home.to_str().expect("UTF-8")),
        "path in: {shown}"
    );
}

#[test]
fn reads_the_opened_file_by_value_and_through_a_shared_reference() {
    let tree = Tree::new();
    let other = tree.in_project("b.jsonl");
    tree.write(&other, OTHER_CONTENT);
    let gate = tree.gate();
    for read in READ_WAYS {
        let mut owned = gate.open(&other).expect("allowed");
        assert_eq!(read(&mut owned), OTHER_CONTENT);
        let shared = gate.open(&other).expect("allowed");
        assert_eq!(read(&mut &shared), OTHER_CONTENT);
    }
}

#[test]
fn shows_no_part_of_the_requested_or_the_real_path_in_debug_output() {
    let tree = Tree::new();
    let real = tree.home.join("outside").join("notes.jsonl");
    let requested = tree.link("linked.jsonl", &real);
    let opened = tree.gate().open(&requested).expect("a linked transcript");
    assert!(opened.via_symlink());
    // The parts of the temporary directory above the tree are left out: short ones
    // such as `tmp` could match the debug output by chance.
    let temp = tree.home.parent().expect("temporary directory");
    let below = [&requested, &real]
        .into_iter()
        .flat_map(|path| path.strip_prefix(temp).expect("in the tree").components());
    let parts: Vec<&OsStr> = below
        .map(|part| part.as_os_str())
        .chain(temp.file_name())
        .collect();
    for shown in [format!("{opened:?}"), format!("{opened:#?}")] {
        for part in &parts {
            let part = part.to_str().expect("UTF-8");
            assert!(!shown.contains(part), "{part} in: {shown}");
        }
    }
}

#[test]
fn refuses_relative_paths_and_parent_components() {
    let tree = Tree::new();
    let gate = tree.gate();
    let escape = tree.project.join("..").join("..").join(".credentials.json");
    tree.assert_refused(gate.open(&escape), SafeFsError::InvalidPath);
    let back_in = tree.project.join("..").join("-home-user-app").join(SESSION);
    tree.assert_refused(gate.open(&back_in), SafeFsError::InvalidPath);
    tree.assert_refused(gate.open(Path::new(SESSION)), SafeFsError::InvalidPath);
}

#[test]
fn refuses_a_trailing_separator() {
    let tree = Tree::new();
    let mut path = tree.in_project(SESSION).into_os_string();
    path.push("/");
    tree.assert_refused(tree.gate().open(Path::new(&path)), SafeFsError::InvalidPath);
}

#[test]
fn refuses_paths_that_ask_for_a_directory() {
    let tree = Tree::new();
    let gate = tree.gate();
    let session = tree.in_project(SESSION);
    let session = session.to_str().expect("UTF-8 path");
    // For a file the kernel answers each of these with "not a directory".
    for suffix in ["/.", "/./", "//", "/./.", "/..", "/../"] {
        let path = format!("{session}{suffix}");
        tree.assert_refused(gate.open(Path::new(&path)), SafeFsError::InvalidPath);
    }
    // The file system root, however it is spelled.
    for root in ["/", "/.", "//", "/.."] {
        tree.assert_refused(gate.open(Path::new(root)), SafeFsError::InvalidPath);
    }
    // A `.` component inside the path asks for no directory, nor does a name that
    // ends in a dot.
    let inner = format!("{}/./{SESSION}", tree.project.to_str().expect("UTF-8 path"));
    assert!(gate.open(Path::new(&inner)).is_ok());
    assert!(gate.open(Path::new(session)).is_ok());
    tree.assert_refused(
        gate.open(&tree.in_project("a.jsonl.")),
        SafeFsError::NotAllowed,
    );
}

#[test]
fn refuses_absolute_paths_outside_the_transcript_directory() {
    let tree = Tree::new();
    let gate = tree.gate();
    let outside = tree.home.join("outside").join("notes.jsonl");
    tree.assert_refused(gate.open(&outside), SafeFsError::NotAllowed);
    tree.assert_refused(
        gate.open(&tree.root.join("settings.json")),
        SafeFsError::NotAllowed,
    );
    tree.assert_refused(
        gate.open(&tree.root.join("projects")),
        SafeFsError::NotAllowed,
    );
    tree.assert_refused(
        gate.open(Path::new("/etc/hostname")),
        SafeFsError::NotAllowed,
    );
}

#[test]
fn refuses_siblings_that_share_a_prefix_with_the_root() {
    let tree = Tree::new();
    let gate = tree.gate();
    let siblings = [
        tree.root.join("projects-evil").join("x.jsonl"),
        tree.home
            .join(".claude-evil")
            .join("projects")
            .join("x.jsonl"),
    ];
    for sibling in siblings {
        fs::create_dir_all(sibling.parent().expect("parent")).expect("directory");
        tree.write(&sibling, CONTENT);
        tree.assert_refused(gate.open(&sibling), SafeFsError::NotAllowed);
    }
}

#[test]
fn refuses_roots_that_are_relative_or_contain_parent_components() {
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt;

    let tree = Tree::new();
    let roots = [
        (PathBuf::from(".claude"), SafeFsError::InvalidPath),
        (
            tree.home.join("..").join("home").join(".claude"),
            SafeFsError::InvalidPath,
        ),
        (
            tree.home.join(OsStr::from_bytes(b"\xff")),
            SafeFsError::NonUtf8Path,
        ),
    ];
    for (root, expected) in roots {
        let result = SafeFs::new(&[tree.root.clone(), root], tree.deny());
        tree.assert_refused(result, expected);
    }
}

#[test]
fn refuses_roots_that_a_denied_location_covers() {
    let tree = Tree::new();
    let inside = tree.home.join(".kube").join("claude");
    fs::create_dir_all(inside.join("projects")).expect("directory");
    let result = SafeFs::new(std::slice::from_ref(&inside), tree.deny());
    tree.assert_refused(result, SafeFsError::InvalidContext);
    for target in [tree.home.clone(), tree.root.join("projects")] {
        let docker = tree.home.join(".docker");
        symlink(&target, &docker).expect("symbolic link");
        let result = SafeFs::new(std::slice::from_ref(&tree.root), tree.deny());
        tree.assert_refused(result, SafeFsError::InvalidContext);
        fs::remove_file(&docker).expect("remove the link");
    }
}

#[test]
fn keeps_the_linux_limits_on_names_and_paths() {
    // `NAME_MAX` and `PATH_MAX` of Linux.
    const NAME_MAX: usize = 255;
    const PATH_MAX: usize = 4096;
    let base = Path::new("/r");
    assert!(normalize(&base.join("n".repeat(NAME_MAX))).is_ok());
    let long_name = base.join("n".repeat(NAME_MAX + 1));
    assert_eq!(normalize(&long_name), Err(SafeFsError::PathTooLong));
    // `/r/` and then directories of one letter and a separator each.
    let fill = |bytes: usize| base.join("d/".repeat((bytes - 3) / 2)).join("x");
    let longest = fill(PATH_MAX);
    assert_eq!(longest.as_os_str().len(), PATH_MAX);
    assert!(normalize(&longest).is_ok());
    let mut too_long = longest.into_os_string();
    too_long.push("x");
    assert_eq!(
        normalize(Path::new(&too_long)),
        Err(SafeFsError::PathTooLong)
    );
}

#[test]
fn refuses_denied_names_inside_the_root_before_any_lookup() {
    let tree = Tree::new();
    let gate = tree.gate();
    for name in [
        ".credentials.json",
        ".Credentials.JSON",
        "deploy.key",
        "DEPLOY.KEY",
    ] {
        tree.assert_refused(gate.open(&tree.in_project(name)), SafeFsError::Denied);
    }
}

#[test]
fn refuses_links_whose_target_is_denied() {
    let tree = Tree::new();
    let gate = tree.gate();
    let ssh_key = tree.home.join(".ssh").join("id_ed25519");
    let targets = [
        ssh_key.clone(),
        tree.root.join(".credentials.json"),
        tree.root.join("state").join("run.json"),
        tree.data.join("index.db"),
        PathBuf::from("/dev/null"),
    ];
    for (index, target) in targets.iter().enumerate() {
        let link = tree.link(&format!("link-{index}.jsonl"), target);
        tree.assert_refused(gate.open(&link), SafeFsError::Denied);
    }
    let dir_link = tree.link("keys", &tree.home.join(".ssh"));
    tree.assert_refused(gate.open(&dir_link.join("id_ed25519")), SafeFsError::Denied);
    tree.link("chain-3.jsonl", &ssh_key);
    tree.link("chain-2.jsonl", &tree.in_project("chain-3.jsonl"));
    let chain = tree.link("chain-1.jsonl", &tree.in_project("chain-2.jsonl"));
    tree.assert_refused(gate.open(&chain), SafeFsError::Denied);
}

#[test]
fn refuses_links_named_like_denied_files() {
    let tree = Tree::new();
    let gate = tree.gate();
    let store = tree.home.join("dotfiles");
    fs::create_dir_all(&store).expect("directory");
    // A dotfile manager links single files; the stored files have plain names.
    let linked = [
        (
            tree.home.join("certs").join("server.pem"),
            store.join("server-cert"),
        ),
        (
            tree.home.join("keys").join("id_deploy"),
            store.join("deploy"),
        ),
    ];
    for (index, (name, stored)) in linked.iter().enumerate() {
        tree.write(stored, SECRET);
        fs::create_dir_all(name.parent().expect("parent")).expect("directory");
        symlink(stored, name).expect("symbolic link");
        let link = tree.link(&format!("named-{index}.jsonl"), name);
        tree.assert_refused(gate.open(&link), SafeFsError::Denied);
    }
}

#[test]
fn refuses_paths_that_pass_through_a_denied_directory() {
    let tree = Tree::new();
    // Nothing inside a denied directory is looked at, not even on the way back out.
    let through = tree
        .home
        .join(".ssh")
        .join("..")
        .join("outside")
        .join("notes.jsonl");
    let link = tree.link("through.jsonl", &through);
    tree.assert_refused(tree.gate().open(&link), SafeFsError::Denied);
}

#[test]
fn refuses_links_to_credential_and_history_files() {
    let tree = Tree::new();
    let gate = tree.gate();
    let targets = [
        tree.root.join("history.jsonl"),
        tree.root.join(".credentials.json.bak"),
        tree.home.join(".netrc"),
        tree.home.join(".bash_history"),
        tree.home.join(".config").join("gh").join("hosts.yml"),
        tree.home.join("certs").join("server.pem"),
        tree.home.join("keys").join("id_ed25519"),
    ];
    for (index, target) in targets.iter().enumerate() {
        fs::create_dir_all(target.parent().expect("parent")).expect("directory");
        tree.write(target, SECRET);
        let link = tree.link(&format!("secret-{index}.jsonl"), target);
        tree.assert_refused(gate.open(&link), SafeFsError::Denied);
    }
}

#[test]
fn follows_links_to_files_that_are_not_denied() {
    let tree = Tree::new();
    let gate = tree.gate();
    let target = tree.home.join("outside").join("notes.jsonl");
    tree.link("chain-2.jsonl", &target);
    let link = tree.link("chain-1.jsonl", &tree.in_project("chain-2.jsonl"));
    let opened = gate.open(&link).expect("a linked source is read");
    assert!(opened.via_symlink());
    assert_eq!(opened.real_path(), target);
    assert_eq!(read_all(&opened), CONTENT);
    let dir_link = tree.link("elsewhere", &tree.home.join("outside"));
    assert!(gate.open(&dir_link.join("notes.jsonl")).is_ok());
}

#[test]
fn reaches_the_file_through_a_link_back_to_the_root() {
    let tree = Tree::new();
    let back = tree.link("back", &tree.root.join("projects"));
    let looped = back
        .join("-home-user-app")
        .join("back")
        .join("-home-user-app")
        .join(SESSION);
    let opened = tree.gate().open(&looped).expect("resolves inside the root");
    assert!(opened.via_symlink());
    assert_eq!(opened.real_path(), tree.in_project(SESSION));
}

#[test]
fn refuses_cycles_of_links() {
    let tree = Tree::new();
    let gate = tree.gate();
    tree.link("ping.jsonl", &tree.in_project("pong.jsonl"));
    let ping = tree.in_project("ping.jsonl");
    tree.link("pong.jsonl", &ping);
    tree.assert_refused(gate.open(&ping), SafeFsError::SymlinkLoop);
    let selfish = tree.in_project("self.jsonl");
    symlink(&selfish, &selfish).expect("symbolic link");
    tree.assert_refused(gate.open(&selfish), SafeFsError::SymlinkLoop);
}

#[test]
fn follows_at_most_forty_links() {
    // `MAXSYMLINKS` of Linux.
    const MAX_LINKS: usize = 40;
    let tree = Tree::new();
    let gate = tree.gate();
    let mut target = tree.in_project(SESSION);
    for index in 0..=MAX_LINKS {
        target = tree.link(&format!("hop-{index}.jsonl"), &target);
        let result = gate.open(&target);
        if index < MAX_LINKS {
            assert!(result.is_ok(), "{} links", index + 1);
        } else {
            tree.assert_refused(result, SafeFsError::SymlinkLoop);
        }
    }
}

#[test]
fn applies_file_name_rules_to_files_only() {
    let tree = Tree::new();
    // Directories may carry names that the deny list reserves for files.
    let dir = tree.project.join("id_work").join("history.jsonl");
    fs::create_dir_all(&dir).expect("directory");
    tree.write(&dir.join(SESSION), CONTENT);
    assert!(tree.gate().open(&dir.join(SESSION)).is_ok());
}

#[test]
fn opens_transcripts_below_links_named_like_denied_files() {
    let tree = Tree::new();
    let base = tree.home.parent().expect("parent");
    // A linked home or project directory may carry a name the deny list reserves for
    // files; only the file at the end is judged by its name.
    for name in ["id_bob", "work.pem", "history.jsonl", ".npmrc"] {
        let store = base.join(format!("store-{name}"));
        let project = store.join(".claude").join("projects").join("p");
        fs::create_dir_all(&project).expect("directory");
        tree.write(&project.join(SESSION), CONTENT);
        let home = base.join(name);
        symlink(&store, &home).expect("symbolic link");
        let root = home.join(".claude");
        let context = DenyContext {
            home: home.clone(),
            claude_config_dirs: vec![root.clone()],
            ..tree.context()
        };
        let deny = DenyList::new(&context).expect("valid context");
        let gate = SafeFs::new(std::slice::from_ref(&root), deny).expect("valid root");
        let path = root.join("projects").join("p").join(SESSION);
        assert!(gate.open(&path).is_ok(), "{name}");
    }
    let elsewhere = tree.home.join("outside").join("proj");
    fs::create_dir_all(&elsewhere).expect("directory");
    tree.write(&elsewhere.join(SESSION), CONTENT);
    let linked = tree.root.join("projects").join("id_proj");
    symlink(&elsewhere, &linked).expect("symbolic link");
    assert!(tree.gate().open(&linked.join(SESSION)).is_ok());
}

#[test]
fn refuses_to_pass_through_a_file_as_if_it_were_a_directory() {
    let tree = Tree::new();
    let gate = tree.gate();
    let key_dir = tree.project.join("k");
    fs::create_dir_all(&key_dir).expect("directory");
    tree.write(&key_dir.join("notes.txt"), SECRET);
    let targets = [
        format!("{SESSION}/.."),
        format!("{SESSION}/."),
        format!("{SESSION}/"),
        format!("k/notes.txt/../../{SESSION}"),
    ];
    for (index, target) in targets.iter().enumerate() {
        let link = tree.link(&format!("through-{index}.jsonl"), Path::new(target));
        tree.assert_refused(
            gate.open(&link),
            SafeFsError::Io(std::io::ErrorKind::NotADirectory),
        );
    }
}

/// Builds a chain of links in `dir` whose resolution takes exactly `total` steps and
/// ends at a transcript; returns the requested path. A step is a component of the
/// requested path or of a link target, and `x/../` costs two.
fn chain_of_steps(dir: &Path, total: usize) -> PathBuf {
    // Short link targets: macOS keeps at most 1 023 bytes in one.
    const LINKS: usize = 13;
    const MAX_FILLER: usize = 180;
    let name = |index: usize| format!("s{total}-{index}.jsonl");
    let requested = dir.join(name(0));
    let components = requested.components().count() - 1;
    // Every link but the first is named in the target of the one before.
    let rest = total - components - (LINKS - 1);
    let (tail, tail_steps) = if rest.is_multiple_of(2) {
        (format!("deep/{SESSION}"), 2)
    } else {
        (SESSION.to_owned(), 1)
    };
    let filler = (rest - tail_steps) / 2;
    for index in 0..LINKS {
        let repeats = filler / LINKS + usize::from(index < filler % LINKS);
        assert!(repeats <= MAX_FILLER, "{repeats} repeats");
        let next = if index + 1 == LINKS {
            tail.clone()
        } else {
            name(index + 1)
        };
        let target = format!("{}{next}", "x/../".repeat(repeats));
        symlink(&target, dir.join(name(index))).expect("link");
    }
    requested
}

#[test]
fn bounds_the_steps_of_one_resolution() {
    let tree = Tree::new();
    let gate = tree.gate();
    let dir = tree.project.join("m");
    fs::create_dir_all(dir.join("x")).expect("directory");
    fs::create_dir_all(dir.join("deep")).expect("directory");
    tree.write(&dir.join(SESSION), CONTENT);
    tree.write(&dir.join("deep").join(SESSION), CONTENT);
    for total in [MAX_STEPS - 1, MAX_STEPS] {
        let opened = gate.open(&chain_of_steps(&dir, total));
        assert_eq!(read_all(&opened.expect("within the limit")), CONTENT);
    }
    let over = chain_of_steps(&dir, MAX_STEPS + 1);
    tree.assert_refused(gate.open(&over), SafeFsError::PathTooLong);
}

#[test]
fn refuses_files_that_are_not_regular() {
    let tree = Tree::new();
    let gate = tree.gate();
    let fifo = tree.in_project("fifo.jsonl");
    make_fifo(&fifo);
    tree.assert_refused(gate.open(&fifo), SafeFsError::NotRegularFile);
    fs::create_dir(tree.in_project("dir.jsonl")).expect("directory");
    tree.assert_refused(
        gate.open(&tree.in_project("dir.jsonl")),
        SafeFsError::NotRegularFile,
    );
    // A device that got past the resolution is refused on the handle itself.
    let device = PathBuf::from("/dev/null");
    let meta = fs::symlink_metadata(&device).expect("device");
    let walked = Walked { path: device, meta };
    tree.assert_refused(gate.open_handle(&walked), SafeFsError::NotRegularFile);
}

#[test]
fn decides_on_the_opened_file_when_the_path_is_swapped_for_a_link() {
    let tree = Tree::new();
    let gate = tree.gate();
    let path = tree.in_project(SESSION);
    let walked = walk_with(&gate, &path);
    // Moved, not removed, so that the link cannot reuse its inode number.
    fs::rename(&path, tree.in_project("kept.jsonl")).expect("move");
    symlink(tree.home.join(".ssh").join("id_ed25519"), &path).expect("swap");
    tree.assert_refused(gate.open_handle(&walked), SafeFsError::Changed);
}

#[test]
fn does_not_block_when_the_path_is_swapped_for_a_fifo() {
    let tree = Tree::new();
    let path = tree.in_project(SESSION);
    let gate = tree.gate();
    let walked = walk_with(&gate, &path);
    fs::rename(&path, tree.in_project("kept.jsonl")).expect("move");
    make_fifo(&path);
    let result = open_with_timeout(move || gate.open_handle(&walked).map(|_| ()));
    tree.assert_refused(result, SafeFsError::Changed);
}

#[test]
fn refuses_a_file_renamed_after_it_was_opened() {
    let tree = Tree::new();
    let gate = tree.gate();
    let path = tree.in_project(SESSION);
    let walked = walk_with(&gate, &path);
    let handle = gate.open_handle(&walked).expect("regular transcript");
    fs::rename(&path, tree.in_project("moved.jsonl")).expect("rename");
    tree.assert_refused(read_handle(&path, &walked, &handle), SafeFsError::Changed);
}

#[test]
fn refuses_a_file_removed_after_it_was_opened() {
    let tree = Tree::new();
    let gate = tree.gate();
    let path = tree.in_project(SESSION);
    let walked = walk_with(&gate, &path);
    let handle = gate.open_handle(&walked).expect("regular transcript");
    fs::remove_file(&path).expect("remove");
    // The kernel names a removed file "<path> (deleted)"; a decoy of that name exists.
    tree.write(&tree.in_project(&format!("{SESSION} (deleted)")), CONTENT);
    tree.assert_refused(read_handle(&path, &walked, &handle), SafeFsError::Changed);
}

#[test]
fn refuses_a_file_removed_before_it_was_opened() {
    let tree = Tree::new();
    let gate = tree.gate();
    let path = tree.in_project(SESSION);
    let walked = walk_with(&gate, &path);
    fs::remove_file(&path).expect("remove");
    tree.assert_refused(gate.open_handle(&walked), SafeFsError::Changed);
}

#[test]
fn reports_a_missing_file_or_a_link_at_the_resolved_path_as_a_change() {
    // Where the real path is resolved from the name again, a file moved or removed
    // since shows up as missing, and a link swapped in as a cycle under `O_NOFOLLOW`.
    let changed = [
        io::Error::from(io::ErrorKind::NotFound),
        io::Error::from_raw_os_error(libc::ELOOP),
    ];
    for error in changed {
        assert_eq!(changed_since_resolution(error), SafeFsError::Changed);
    }
    let denied = io::Error::from(io::ErrorKind::PermissionDenied);
    assert_eq!(
        changed_since_resolution(denied),
        SafeFsError::PermissionDenied
    );
}

#[test]
fn refuses_a_handle_whose_file_has_no_name_left() {
    let tree = Tree::new();
    let path = tree.in_project(SESSION);
    let file = fs::OpenOptions::new()
        .read(true)
        .open(&path)
        .expect("readable");
    fs::remove_file(&path).expect("remove");
    let meta = file.metadata().expect("metadata");
    tree.assert_refused(tree.gate().check_handle(&meta), SafeFsError::Changed);
}

#[test]
fn refuses_chains_that_pass_through_a_denied_location() {
    let tree = Tree::new();
    let gate = tree.gate();
    let store = tree.home.join("dotfiles");
    // Dotfile managers link single files into directories that already exist.
    let linked_files = [
        tree.home.join(".ssh").join("known_hosts"),
        tree.home.join(".aws").join("credentials"),
        tree.root.join("state").join("run2.json"),
    ];
    for (index, linked) in linked_files.iter().enumerate() {
        let stored = store.join(format!("file-{index}"));
        fs::create_dir_all(&store).expect("directory");
        fs::create_dir_all(linked.parent().expect("parent")).expect("directory");
        tree.write(&stored, SECRET);
        symlink(&stored, linked).expect("symbolic link");
        let link = tree.link(&format!("chain-{index}.jsonl"), linked);
        tree.assert_refused(gate.open(&link), SafeFsError::Denied);
    }
    // A linked directory inside a denied one, reached by a relative link.
    let profiles = store.join("aws-profiles");
    fs::create_dir_all(&profiles).expect("directory");
    tree.write(&profiles.join("work"), SECRET);
    symlink(&profiles, tree.home.join(".aws").join("profiles")).expect("symbolic link");
    let relative = Path::new("../../../.aws/profiles/work");
    let link = tree.link("relative.jsonl", relative);
    tree.assert_refused(gate.open(&link), SafeFsError::Denied);
}

/// Links a stored copy into place the way a dotfile manager does.
fn stow(tree: &Tree, stored: &Path, linked: &Path) {
    for dir in [stored, linked] {
        fs::create_dir_all(dir.parent().expect("parent")).expect("directory");
    }
    tree.write(stored, SECRET);
    symlink(stored, linked).expect("symbolic link");
}

#[test]
fn refuses_the_stored_copy_of_a_secret_linked_into_a_denied_directory() {
    let tree = Tree::new();
    let store = tree.home.join("dotfiles");
    let nix = tree
        .home
        .parent()
        .expect("parent")
        .join("nix")
        .join("store");
    let stored = [
        (
            store.join("aws").join("credentials"),
            tree.home.join(".aws").join("credentials"),
        ),
        (
            store.join("ssh").join("config"),
            tree.home.join(".ssh").join("config"),
        ),
        (
            store.join("gh").join("hosts.yml"),
            tree.home.join(".config").join("gh").join("hosts.yml"),
        ),
        (
            store.join("claude-state").join("run3.json"),
            tree.root.join("state").join("run3.json"),
        ),
        (
            nix.join("abcd-ssh-known-hosts"),
            tree.home.join(".ssh").join("known_hosts"),
        ),
    ];
    for (stored, linked) in &stored {
        stow(&tree, stored, linked);
    }
    let gate = tree.gate();
    for (index, (stored, _)) in stored.iter().enumerate() {
        let link = tree.link(&format!("stored-{index}.jsonl"), stored);
        tree.assert_refused(gate.open(&link), SafeFsError::Denied);
    }
}

#[test]
fn refuses_the_stored_copy_linked_after_the_gate_was_built_once_observed() {
    let tree = Tree::new();
    let gate = tree.gate();
    let stored = tree
        .home
        .join("dotfiles")
        .join("claude-state")
        .join("run4.json");
    stow(&tree, &stored, &tree.root.join("state").join("run4.json"));
    gate.observe_denied_files();
    let link = tree.link("stored.jsonl", &stored);
    tree.assert_refused(gate.open(&link), SafeFsError::Denied);
}

#[test]
fn refuses_files_not_named_like_transcripts() {
    let tree = Tree::new();
    let gate = tree.gate();
    for name in ["notes.bin", ".hidden.jsonl", "a.jsonl.bak"] {
        let path = tree.in_project(name);
        tree.write(&path, CONTENT);
        tree.assert_refused(gate.open(&path), SafeFsError::NotAllowed);
    }
    // The requested name counts even when it is a link to a transcript.
    let link = tree.link("session.bin", &tree.in_project(SESSION));
    tree.assert_refused(gate.open(&link), SafeFsError::NotAllowed);
}

#[test]
fn refuses_links_that_give_another_file_a_transcript_name() {
    let tree = Tree::new();
    let gate = tree.gate();
    let targets = [
        tree.home.join("dotfiles").join("aws").join("credentials"),
        tree.home.join("dotfiles").join("ssh").join("config"),
        tree.home.join(".claude.json"),
        tree.root
            .join("backups")
            .join(".claude.json.backup.1700000000"),
        tree.home.join("outside").join("notes.md"),
    ];
    for (index, target) in targets.iter().enumerate() {
        fs::create_dir_all(target.parent().expect("parent")).expect("directory");
        tree.write(target, SECRET);
        let link = tree.link(&format!("renamed-{index}.jsonl"), target);
        tree.assert_refused(gate.open(&link), SafeFsError::NotAllowed);
    }
}

#[test]
fn refuses_links_named_like_transcripts_to_files_whose_real_name_ends_in_json() {
    let tree = Tree::new();
    let gate = tree.gate();
    let outside = tree.home.join("outside");
    let targets = [
        tree.root.join("settings.json"),
        tree.root.join("plugins").join("config.json"),
        tree.project.join("subagents").join("agent-a1.meta.json"),
        outside.join("SETTINGS.JSON"),
        outside.join("notes.jsonl.json"),
        outside.join("notes.jsonl."),
        outside.join("notes.jsonl "),
    ];
    for (index, target) in targets.iter().enumerate() {
        fs::create_dir_all(target.parent().expect("parent")).expect("directory");
        tree.write(target, SECRET);
        let link = tree.link(&format!("linked-{index}.jsonl"), target);
        tree.assert_refused(gate.open(&link), SafeFsError::NotAllowed);
    }
    // A name ending in `.json` is not a transcript at its real path, link or not.
    let side = tree.in_project("custom-title.json");
    tree.write(&side, CONTENT);
    tree.assert_refused(gate.open(&side), SafeFsError::NotAllowed);
}

/// Names of the side files of the transcript directory, which are not transcripts.
const SIDE_FILES: [&str; 6] = [
    "MEMORY.md",
    "memory.md",
    "auto-mode-classifier-error.txt",
    "private.jsonl.superseded-anything.txt",
    "a.jsonl.superseded-1700000000",
    "custom-title.json",
];

#[test]
fn refuses_links_named_like_transcripts_to_side_files() {
    let tree = Tree::new();
    let gate = tree.gate();
    for (index, name) in SIDE_FILES.iter().enumerate() {
        let target = tree.home.join("notes").join(name);
        fs::create_dir_all(target.parent().expect("parent")).expect("directory");
        tree.write(&target, SECRET);
        let link = tree.link(&format!("side-{index}.jsonl"), &target);
        tree.assert_refused(gate.open(&link), SafeFsError::NotAllowed);
    }
}

#[test]
fn refuses_side_files_and_links_named_like_them_even_to_a_transcript() {
    let tree = Tree::new();
    let gate = tree.gate();
    let notes = tree.home.join("outside").join("notes.jsonl");
    for (index, name) in SIDE_FILES.iter().enumerate() {
        let dir = tree.project.join(format!("side-{index}"));
        fs::create_dir_all(&dir).expect("directory");
        let plain = dir.join(name);
        tree.write(&plain, CONTENT);
        tree.assert_refused(gate.open(&plain), SafeFsError::NotAllowed);
        // Each link gets a directory of its own: two of the names differ only in letter
        // case, and a file system that ignores case would take them for one name.
        let links = format!("link-{index}");
        fs::create_dir_all(tree.in_project(&links)).expect("directory");
        let linked = tree.link(&format!("{links}/{name}"), &notes);
        tree.assert_refused(gate.open(&linked), SafeFsError::NotAllowed);
    }
    let renamed = tree.link("x.json", &notes);
    tree.assert_refused(gate.open(&renamed), SafeFsError::NotAllowed);
}

#[test]
fn refuses_other_names_without_looking_at_the_file_system() {
    let tree = Tree::new();
    let gate = tree.gate();
    // The answer must not tell whether a file of another name exists.
    for name in ["missing.json", "missing.txt", "MEMORY.md", "gone/x.json"] {
        tree.assert_refused(gate.open(&tree.in_project(name)), SafeFsError::NotAllowed);
    }
    let fifo = tree.in_project("fifo.json");
    make_fifo(&fifo);
    let result = open_with_timeout(move || gate.open(&fifo).map(|_| ()));
    tree.assert_refused(result, SafeFsError::NotAllowed);
}

#[test]
fn refuses_other_names_in_an_unreadable_directory_where_permissions_apply() {
    let tree = Tree::new();
    let gate = tree.gate();
    let locked = tree.project.join("locked");
    fs::create_dir(&locked).expect("directory");
    let path = locked.join("x.json");
    tree.write(&path, CONTENT);
    fs::set_permissions(&locked, fs::Permissions::from_mode(NO_ACCESS)).expect("chmod");
    let applies = permissions_apply(&path);
    let result = gate.open(&path);
    fs::set_permissions(&locked, fs::Permissions::from_mode(OWNER_ONLY)).expect("chmod back");
    if !applies {
        return;
    }
    // A look at the file system would fail on the directory: the name alone decides.
    tree.assert_refused(result, SafeFsError::NotAllowed);
}

#[test]
fn refuses_the_stored_copy_of_a_side_file_linked_after_the_gate_was_built() {
    let tree = Tree::new();
    let gate = tree.gate();
    let stored = tree.home.join("dotfiles").join("gh").join("MEMORY.md");
    let linked = tree.home.join(".config").join("gh").join("MEMORY.md");
    stow(&tree, &stored, &linked);
    let link = tree.link("memory.jsonl", &stored);
    tree.assert_refused(gate.open(&link), SafeFsError::NotAllowed);
}

#[test]
fn opens_links_named_like_transcripts_to_files_whose_real_name_ends_in_jsonl() {
    let tree = Tree::new();
    let gate = tree.gate();
    let outside = tree.home.join("outside");
    let targets = [
        tree.in_project(SESSION),
        outside.join("notes.jsonl"),
        outside.join("NOTES2.JSONL"),
        outside.join("notes.json.jsonl"),
    ];
    for (index, target) in targets.iter().enumerate() {
        tree.write(target, CONTENT);
        let link = tree.link(&format!("linked-{index}.jsonl"), target);
        let opened = gate.open(&link).expect("a linked transcript is read");
        assert!(opened.via_symlink());
        assert_eq!(opened.real_path(), target);
        assert_eq!(read_all(&opened), CONTENT);
    }
}

#[test]
fn opens_transcripts_that_dotfile_managers_link_under_their_own_names() {
    let tree = Tree::new();
    let gate = tree.gate();
    let session = "2f0c8a8e-1b7d-4c55-9b39-0d6f2c9b8a11.jsonl";
    let store = tree.home.join("dotfiles").join("claude").join("projects");
    let nix = tree
        .home
        .parent()
        .expect("parent")
        .join("nix")
        .join("store");
    // A single file, a whole project directory, and a home-manager file tree.
    let file = store.join("-home-user-app").join(session);
    let project = store.join("-home-user-lib");
    let managed = nix
        .join("abcd-home-manager-files")
        .join(".claude")
        .join("projects")
        .join("-home-user-web");
    for path in [&file, &project.join(session), &managed.join(session)] {
        fs::create_dir_all(path.parent().expect("parent")).expect("directory");
        tree.write(path, CONTENT);
    }
    let projects = tree.root.join("projects");
    symlink(&project, projects.join("-home-user-lib")).expect("symbolic link");
    symlink(&managed, projects.join("-home-user-web")).expect("symbolic link");
    let requested = [
        tree.link(session, &file),
        projects.join("-home-user-lib").join(session),
        projects.join("-home-user-web").join(session),
    ];
    for path in &requested {
        let opened = gate.open(path).expect("a linked transcript is read");
        assert!(opened.via_symlink());
        assert_eq!(read_all(&opened), CONTENT);
    }
}

#[test]
fn links_from_denied_directories_to_the_home_or_a_whole_transcript_directory_deny_nothing() {
    let tree = Tree::new();
    let ssh = tree.home.join(".ssh");
    symlink(&tree.home, ssh.join("home")).expect("symbolic link");
    symlink(&tree.root, ssh.join("root")).expect("symbolic link");
    symlink(tree.root.join("projects"), ssh.join("projects")).expect("symbolic link");
    let opened = tree.gate().open(&tree.in_project(SESSION));
    assert_eq!(read_all(&opened.expect("a transcript")), CONTENT);
}

#[test]
fn refuses_what_denied_directories_link_to_inside_the_transcript_directory() {
    let tree = Tree::new();
    let token = tree.project.join("dotfiles").join("token.jsonl");
    fs::create_dir_all(token.parent().expect("parent")).expect("directory");
    tree.write(&token, SECRET);
    let aws = tree.home.join(".aws");
    fs::create_dir_all(&aws).expect("directory");
    symlink(&token, aws.join("token.jsonl")).expect("symbolic link");
    let other = tree.root.join("projects").join("-home-user-lib");
    fs::create_dir_all(&other).expect("directory");
    tree.write(&other.join(SESSION), SECRET);
    symlink(&other, tree.home.join(".ssh").join("project")).expect("symbolic link");
    let gate = tree.gate();
    tree.assert_refused(gate.open(&token), SafeFsError::Denied);
    tree.assert_refused(gate.open(&other.join(SESSION)), SafeFsError::Denied);
    assert!(gate.open(&tree.in_project(SESSION)).is_ok());
}

#[test]
fn keeps_refusing_a_file_that_a_removed_link_led_to_until_the_gate_is_built_again() {
    let tree = Tree::new();
    let shared = tree.project.join("shared");
    fs::create_dir_all(&shared).expect("directory");
    let kept = shared.join("kept.jsonl");
    tree.write(&kept, SECRET);
    let identity = |path: &Path| sys::facts(&fs::metadata(path).expect("metadata")).expect("facts");
    let before = identity(&kept).id;
    let link = tree.home.join(".ssh").join("shared");
    symlink(&shared, &link).expect("symbolic link");
    let gate = tree.gate();
    tree.assert_refused(gate.open(&kept), SafeFsError::Denied);
    fs::remove_file(&link).expect("remove the link");
    gate.observe_denied_files();
    // The file stays in place with the same identity, which the gate still knows.
    assert_eq!(identity(&kept).id, before);
    tree.assert_refused(gate.open(&kept), SafeFsError::Denied);
    // The directory is no longer denied by path: a file created there since is read.
    let created = shared.join("created.jsonl");
    tree.write(&created, CONTENT);
    let opened = gate.open(&created).expect("no link leads here any more");
    assert_eq!(read_all(&opened), CONTENT);
    // A gate built again, as when the application starts again, has forgotten it.
    let rebuilt = tree.gate().open(&kept).expect("forgotten by a new gate");
    assert_eq!(read_all(&rebuilt), SECRET);
}

#[test]
fn refuses_what_denied_directories_link_to_inside_a_linked_transcript_directory() {
    let tree = Tree::new();
    let sync = tree.home.join("sync");
    fs::rename(tree.root.join("projects"), &sync).expect("move");
    symlink(&sync, tree.root.join("projects")).expect("symbolic link");
    let gate = tree.gate();
    // A file and a directory of a store kept below the real transcript directory, and
    // a transcript that a denied directory links to.
    let stored = sync.join("dotfiles").join("aws");
    fs::create_dir_all(stored.join("sso")).expect("directory");
    tree.write(&stored.join("tokens.jsonl"), SECRET);
    tree.write(&stored.join("sso").join("cache.jsonl"), SECRET);
    tree.write(&sync.join("-home-user-app").join("b.jsonl"), CONTENT);
    let aws = tree.home.join(".aws");
    fs::create_dir_all(&aws).expect("directory");
    symlink(stored.join("tokens.jsonl"), aws.join("tokens.jsonl")).expect("symbolic link");
    symlink(stored.join("sso"), aws.join("sso")).expect("symbolic link");
    let linked = sync.join("-home-user-app").join("b.jsonl");
    symlink(linked, aws.join("session")).expect("symbolic link");
    symlink(&sync, aws.join("all")).expect("symbolic link");
    gate.observe_denied_files();
    let requested = tree.root.join("projects").join("dotfiles").join("aws");
    for path in [
        requested.join("tokens.jsonl"),
        requested.join("sso").join("cache.jsonl"),
        tree.in_project("b.jsonl"),
    ] {
        tree.assert_refused(gate.open(&path), SafeFsError::Denied);
    }
    // A link to the whole transcript directory denies nothing.
    assert!(gate.open(&tree.in_project(SESSION)).is_ok());
    let rebuilt = SafeFs::new(std::slice::from_ref(&tree.root), tree.deny()).expect("valid root");
    assert!(rebuilt.open(&tree.in_project(SESSION)).is_ok());
}

#[test]
fn refuses_a_hard_link_to_a_key_whose_original_name_is_gone() {
    let tree = Tree::new();
    let gate = tree.gate();
    let key = tree.home.join(".ssh").join("id_ed25519");
    let alias = tree.in_project("key.jsonl");
    fs::hard_link(&key, &alias).expect("hard link");
    fs::remove_file(&key).expect("remove the original name");
    tree.assert_refused(gate.open(&alias), SafeFsError::Denied);
}

/// Room enough in an identity set for every file of a test.
const ROOMY: usize = 1 << 10;

/// A gate whose identity sets have the given bounds.
fn gate_with_limits(tree: &Tree, limits: Limits) -> SafeFs {
    let deny = DenyList::with_limits(&tree.context(), limits).expect("valid context");
    SafeFs::new(std::slice::from_ref(&tree.root), deny).expect("valid root")
}

#[test]
fn opens_transcripts_past_the_credential_limit_and_forgets_the_oldest_one_a_known_limit() {
    const KEPT: usize = 3;
    let tree = Tree::new();
    let limits = Limits {
        credentials: KEPT,
        per_store: ROOMY,
        per_changing_dir: ROOMY,
    };
    let gate = gate_with_limits(&tree, limits);
    let credentials = tree.root.join(".credentials.json");
    let first = tree.in_project("first.jsonl");
    fs::hard_link(&credentials, &first).expect("hard link");
    // Every replaced file stays alive under another name, so that no inode number is
    // handed out again, as on file systems that do not reuse freed numbers soon.
    let kept = tree.home.join("outside");
    let replace = |index: usize| {
        if index > 0 {
            let old = kept.join(format!("old-{index}"));
            fs::hard_link(&credentials, old).expect("hard link");
        }
        let fresh = tree.root.join("fresh.tmp");
        tree.write(&fresh, SECRET);
        fs::rename(&fresh, &credentials).expect("replace");
    };
    for index in 0..KEPT - 1 {
        replace(index);
        assert!(gate.open(&tree.in_project(SESSION)).is_ok());
    }
    tree.assert_refused(gate.open(&first), SafeFsError::Denied);
    // Past the limit transcripts keep opening.
    for index in KEPT - 1..2 * KEPT {
        replace(index);
        assert!(gate.open(&tree.in_project(SESSION)).is_ok());
    }
    // Every open sees the current credential file, so its identity stays.
    let current = tree.in_project("current.jsonl");
    fs::hard_link(&credentials, &current).expect("hard link");
    fs::remove_file(&credentials).expect("remove the original name");
    tree.assert_refused(gate.open(&current), SafeFsError::Denied);
    // Known limit: the first credential file went unseen longest, its identity was
    // forgotten, and its hard link is read like a transcript.
    let opened = gate.open(&first).expect("a forgotten identity");
    assert_eq!(read_all(&opened), SECRET);
}

#[test]
fn forgets_only_the_removed_store_secret_unseen_longest_past_the_limit_a_known_limit() {
    let tree = Tree::new();
    let limits = Limits {
        credentials: ROOMY,
        per_store: 1,
        per_changing_dir: ROOMY,
    };
    let gate = gate_with_limits(&tree, limits);
    let [_, room, _] = gate.deny.identity_limits();
    // The key in `.ssh` stays in place; it was seen before any other file.
    let key = tree.home.join(".ssh").join("id_ed25519");
    let aws = tree.home.join(".aws");
    fs::create_dir_all(&aws).expect("directory");
    let token = aws.join("token");
    tree.write(&token, SECRET);
    gate.observe_denied_files();
    // The token is removed; its hard link keeps the inode number in use.
    let removed = tree.in_project("token.jsonl");
    fs::hard_link(&token, &removed).expect("hard link");
    fs::remove_file(&token).expect("remove the original name");
    // Files that stay in place fill the set with the key and the removed token.
    let profiles = room - 2;
    for index in 0..profiles {
        tree.write(&aws.join(format!("profile-{index}")), SECRET);
    }
    gate.observe_denied_files();
    tree.assert_refused(gate.open(&removed), SafeFsError::Denied);
    tree.write(&aws.join(format!("profile-{profiles}")), SECRET);
    gate.observe_denied_files();
    assert!(gate.open(&tree.in_project(SESSION)).is_ok());
    // Seen by every observation, the key is kept past the limit.
    let alias = tree.in_project("key.jsonl");
    fs::hard_link(&key, &alias).expect("hard link");
    fs::remove_file(&key).expect("remove the original name");
    tree.assert_refused(gate.open(&alias), SafeFsError::Denied);
    // Known limit: the removed token went unseen longest, its identity was forgotten,
    // and its hard link is read like a transcript.
    let opened = gate.open(&removed).expect("a forgotten identity");
    assert_eq!(read_all(&opened), SECRET);
}

#[test]
fn keeps_the_identity_of_a_removed_key_however_often_browser_profiles_change() {
    const ROUNDS: usize = 3;
    let tree = Tree::new();
    let limits = Limits {
        credentials: ROOMY,
        per_store: 1,
        per_changing_dir: 1,
    };
    let gate = gate_with_limits(&tree, limits);
    let key = tree.home.join(".ssh").join("id_ed25519");
    let alias = tree.in_project("key.jsonl");
    fs::hard_link(&key, &alias).expect("hard link");
    fs::remove_file(&key).expect("remove the original name");
    let [_, _, room] = gate.deny.identity_limits();
    let cache = tree.home.join(".mozilla").join("cache");
    // Browser files go to a set of their own: churn of several times its limit, more
    // than the store set holds, cannot push the identity of the key out.
    for round in 0..ROUNDS {
        fs::create_dir_all(&cache).expect("directory");
        for index in 0..=room {
            tree.write(&cache.join(format!("{round}-{index}")), b"c");
        }
        gate.observe_denied_files();
        fs::remove_dir_all(&cache).expect("clear the cache");
        tree.assert_refused(gate.open(&alias), SafeFsError::Denied);
    }
    assert!(gate.open(&tree.in_project(SESSION)).is_ok());
}

#[test]
fn refuses_a_hard_link_to_a_browser_or_state_file_whose_original_name_is_gone() {
    let tree = Tree::new();
    let cookies = tree.home.join(".mozilla").join("firefox").join("cookies");
    fs::create_dir_all(cookies.parent().expect("parent")).expect("directory");
    tree.write(&cookies, SECRET);
    let state = tree.root.join("state").join("run.json");
    let gate = tree.gate();
    for (index, original) in [cookies, state].iter().enumerate() {
        let alias = tree.in_project(&format!("alias-{index}.jsonl"));
        fs::hard_link(original, &alias).expect("hard link");
        fs::remove_file(original).expect("remove the original name");
        tree.assert_refused(gate.open(&alias), SafeFsError::Denied);
    }
}

#[test]
fn keeps_the_newest_identities_of_browser_profiles_once_their_set_is_full() {
    let tree = Tree::new();
    let limits = Limits {
        credentials: ROOMY,
        per_store: ROOMY,
        per_changing_dir: 1,
    };
    let gate = gate_with_limits(&tree, limits);
    let [_, _, room] = gate.deny.identity_limits();
    let cache = tree.home.join(".mozilla").join("cache");
    fs::create_dir_all(&cache).expect("directory");
    for index in 0..room {
        tree.write(&cache.join(format!("old-{index}")), b"c");
    }
    gate.observe_denied_files();
    // The old files live on elsewhere, so that no inode number is handed out again.
    fs::rename(&cache, tree.home.join("outside").join("cache")).expect("move");
    fs::create_dir_all(&cache).expect("directory");
    let newest = cache.join("cookies");
    tree.write(&newest, SECRET);
    gate.observe_denied_files();
    let alias = tree.in_project("cookies.jsonl");
    fs::hard_link(&newest, &alias).expect("hard link");
    fs::remove_file(&newest).expect("remove the original name");
    tree.assert_refused(gate.open(&alias), SafeFsError::Denied);
    assert!(gate.open(&tree.in_project(SESSION)).is_ok());
}

#[test]
fn refuses_unreadable_files_where_permissions_apply() {
    let tree = Tree::new();
    let path = tree.in_project("locked.jsonl");
    tree.write(&path, CONTENT);
    fs::set_permissions(&path, fs::Permissions::from_mode(NO_ACCESS)).expect("chmod");
    if !permissions_apply(&path) {
        return;
    }
    tree.assert_refused(tree.gate().open(&path), SafeFsError::PermissionDenied);
}

#[test]
fn refuses_missing_files() {
    let tree = Tree::new();
    tree.assert_refused(
        tree.gate().open(&tree.in_project("gone.jsonl")),
        SafeFsError::NotFound,
    );
}

#[test]
fn refuses_overlong_paths_and_names() {
    let tree = Tree::new();
    let gate = tree.gate();
    let long_name = "n".repeat(MAX_NAME_BYTES + 1);
    tree.assert_refused(
        gate.open(&tree.in_project(&long_name)),
        SafeFsError::PathTooLong,
    );
    let deep = "d/".repeat(MAX_PATH_BYTES / 2);
    tree.assert_refused(
        gate.open(&tree.project.join(deep)),
        SafeFsError::PathTooLong,
    );
}

#[test]
#[cfg(target_os = "linux")]
fn refuses_links_into_the_process_file_system() {
    let tree = Tree::new();
    let gate = tree.gate();
    let link = tree.link("environ.jsonl", Path::new("/proc/self/environ"));
    tree.assert_refused(gate.open(&link), SafeFsError::Denied);
    // The root link of a process leads anywhere; it is not followed either.
    let outside = tree.home.join("outside").join("notes.jsonl");
    let through_proc =
        Path::new("/proc/self/root").join(outside.strip_prefix("/").expect("absolute"));
    let link = tree.link("root.jsonl", &through_proc);
    tree.assert_refused(gate.open(&link), SafeFsError::Denied);
}

/// Linux file systems accept any bytes in names; APFS refuses names that are not UTF-8.
#[test]
#[cfg(target_os = "linux")]
fn refuses_names_that_are_not_utf8() {
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt;

    let tree = Tree::new();
    let gate = tree.gate();
    let raw = tree.project.join(OsStr::from_bytes(b"\xff\xfe.jsonl"));
    tree.write(&raw, CONTENT);
    tree.assert_refused(gate.open(&raw), SafeFsError::NonUtf8Path);
    let link = tree.link("plain.jsonl", &raw);
    tree.assert_refused(gate.open(&link), SafeFsError::NonUtf8Path);
}

#[test]
fn refuses_files_above_the_size_limit() {
    let tree = Tree::new();
    let limit = u64::try_from(CONTENT.len()).expect("small");
    let path = tree.in_project(SESSION);
    assert!(tree.gate().with_max_file_bytes(limit).open(&path).is_ok());
    let small = tree.gate().with_max_file_bytes(limit - 1);
    tree.assert_refused(small.open(&path), SafeFsError::TooLarge);
    // A sparse file reaches the default limit without using disk space.
    let sparse = tree.in_project("sparse.jsonl");
    File::create(&sparse)
        .and_then(|file| file.set_len(DEFAULT_MAX_FILE_BYTES + 1))
        .expect("sparse");
    tree.assert_refused(tree.gate().open(&sparse), SafeFsError::TooLarge);
}

#[test]
fn refuses_hard_links_and_files_seen_as_credentials_at_startup() {
    let tree = Tree::new();
    let gate = tree.gate();
    let credentials = tree.root.join(".credentials.json");
    let alias = tree.in_project("copy.jsonl");
    fs::hard_link(&credentials, &alias).expect("hard link");
    tree.assert_refused(gate.open(&alias), SafeFsError::MultipleLinks);
    fs::remove_file(&credentials).expect("remove the original name");
    tree.assert_refused(gate.open(&alias), SafeFsError::Denied);
}

#[test]
fn matches_the_deny_list_in_any_unicode_normalization_form() {
    let tree = Tree::new();
    let base = tree.home.parent().expect("parent");
    // The home directory is spelled composed, the directory on disk decomposed.
    let composed = base.join("m\u{00fc}ller");
    let decomposed = base.join("mu\u{0308}ller");
    fs::create_dir_all(decomposed.join(".ssh")).expect("directory");
    tree.write(&decomposed.join(".ssh").join("known_hosts"), SECRET);
    let context = DenyContext {
        home: composed,
        ..tree.context()
    };
    let deny = DenyList::new(&context).expect("valid context");
    let gate = SafeFs::new(std::slice::from_ref(&tree.root), deny).expect("valid root");
    let link = tree.link("nfd.jsonl", &decomposed.join(".ssh").join("known_hosts"));
    tree.assert_refused(gate.open(&link), SafeFsError::Denied);
}

#[test]
fn recognises_a_credential_file_created_after_startup() {
    let tree = Tree::new();
    let credentials = tree.root.join(".credentials.json");
    fs::remove_file(&credentials).expect("no credentials at startup");
    let gate = tree.gate();
    tree.write(&credentials, SECRET);
    let alias = tree.in_project("copy.jsonl");
    fs::hard_link(&credentials, &alias).expect("hard link");
    tree.assert_refused(gate.open(&alias), SafeFsError::MultipleLinks);
    fs::remove_file(&credentials).expect("remove the original name");
    tree.assert_refused(gate.open(&alias), SafeFsError::Denied);
}

#[test]
fn recognises_a_credential_file_replaced_after_startup() {
    let tree = Tree::new();
    let gate = tree.gate();
    let credentials = tree.root.join(".credentials.json");
    let replace = || {
        let fresh = tree.root.join("fresh.tmp");
        tree.write(&fresh, SECRET);
        fs::rename(&fresh, &credentials).expect("replace");
    };
    replace();
    assert!(gate.open(&tree.in_project(SESSION)).is_ok());
    let alias = tree.in_project("copy.jsonl");
    fs::hard_link(&credentials, &alias).expect("hard link");
    replace();
    tree.assert_refused(gate.open(&alias), SafeFsError::Denied);
}

#[test]
fn opens_a_transcript_that_reuses_the_inode_number_of_a_replaced_credential_file() {
    let tree = Tree::new();
    let gate = tree.gate();
    let path = tree.in_project(SESSION);
    let (id, earlier) = identity_and_earlier_holder(&path);
    // A token refresh wrote a new credential file and freed the number of the old one.
    gate.deny.remember_credential(earlier);
    let opened = gate
        .open(&path)
        .expect("a new file, not the old credentials");
    assert_eq!(read_all(&opened), CONTENT);
    gate.deny.remember_credential(id);
    tree.assert_refused(gate.open(&path), SafeFsError::Denied);
}

#[test]
fn opens_a_transcript_that_reuses_the_inode_number_of_a_removed_key() {
    let tree = Tree::new();
    let gate = tree.gate();
    let path = tree.in_project(SESSION);
    let (id, earlier) = identity_and_earlier_holder(&path);
    // A scan found a key that has been removed since.
    gate.deny.remember_store_file(earlier);
    let opened = gate.open(&path).expect("a new file, not the old key");
    assert_eq!(read_all(&opened), CONTENT);
    gate.deny.remember_store_file(id);
    tree.assert_refused(gate.open(&path), SafeFsError::Denied);
}

#[test]
fn recognises_credential_files_reported_by_a_watcher() {
    let tree = Tree::new();
    let credentials = tree.root.join(".credentials.json");
    fs::remove_file(&credentials).expect("no credentials at startup");
    let gate = tree.gate();
    tree.write(&credentials, SECRET);
    gate.observe_denied_files();
    let alias = tree.in_project("copy.jsonl");
    fs::hard_link(&credentials, &alias).expect("hard link");
    fs::remove_file(&credentials).expect("remove the original name");
    tree.assert_refused(gate.open(&alias), SafeFsError::Denied);
}

#[test]
fn recognises_a_credential_file_kept_elsewhere_through_its_link() {
    let tree = Tree::new();
    let credentials = tree.root.join(".credentials.json");
    fs::remove_file(&credentials).expect("remove the plain file");
    let stored = tree.home.join("dotfiles").join("claude-credentials");
    fs::create_dir_all(stored.parent().expect("parent")).expect("directory");
    tree.write(&stored, SECRET);
    symlink(&stored, &credentials).expect("symbolic link");
    let gate = tree.gate();
    let alias = tree.in_project("copy.jsonl");
    fs::hard_link(&stored, &alias).expect("hard link");
    fs::remove_file(&stored).expect("remove the stored name");
    tree.assert_refused(gate.open(&alias), SafeFsError::Denied);
}

#[test]
fn compares_real_paths_without_regard_to_letter_case_or_normal_form() {
    // A case-insensitive file system may report the real path in another spelling
    // than the one the resolution looked up. The comparison folds both, whatever the
    // file system of the test does.
    let dir = Path::new("/home/user/.claude/projects/-home-user-app");
    let same = [
        ("a.jsonl", "A.JSONL"),
        ("stra\u{df}e.jsonl", "STRASSE.jsonl"),
        ("\u{17f}ession.jsonl", "Session.jsonl"),
        ("caf\u{e9}.jsonl", "CAFE\u{301}.jsonl"),
    ];
    for (left, right) in same {
        assert!(same_location(&dir.join(left), &dir.join(right)), "{right}");
    }
    for (left, right) in [("a.jsonl", "b.jsonl"), ("a.jsonl", "a.jsonl.json")] {
        assert!(!same_location(&dir.join(left), &dir.join(right)), "{right}");
    }
}

// The real path comes from the open handle here, so the test holds on any file
// system; elsewhere the gate looks the reported spelling up by name.
#[cfg(target_os = "linux")]
#[test]
fn compares_the_real_path_without_regard_to_letter_case() {
    let tree = Tree::new();
    let gate = tree.gate();
    let path = tree.in_project(SESSION);
    let mut walked = walk_with(&gate, &path);
    let handle = gate.open_handle(&walked).expect("regular transcript");
    walked.path = tree.project.join(SESSION.to_uppercase());
    assert!(read_handle(&path, &walked, &handle).is_ok());
}

#[test]
fn recognises_the_credential_file_of_every_root() {
    let tree = Tree::new();
    let second = tree.home.join(".config").join("claude");
    fs::create_dir_all(second.join("projects")).expect("directory");
    let credentials = second.join(".credentials.json");
    tree.write(&credentials, SECRET);
    let roots = [tree.root.clone(), second];
    let gate = SafeFs::new(&roots, tree.deny()).expect("valid roots");
    let alias = tree.in_project("copy.jsonl");
    fs::hard_link(&credentials, &alias).expect("hard link");
    fs::remove_file(&credentials).expect("remove the original name");
    tree.assert_refused(gate.open(&alias), SafeFsError::Denied);
}

#[test]
fn normalized_paths_never_leave_the_given_prefix() {
    const PARTS: [&str; 4] = ["a", "..", ".", "b"];
    const MAX_DEPTH: u32 = 5;
    let base = Path::new("/r");
    for depth in 0..=MAX_DEPTH {
        for mut code in 0..PARTS.len().pow(depth) {
            let mut path = base.to_path_buf();
            let mut has_parent = false;
            for _ in 0..depth {
                let part = PARTS[code % PARTS.len()];
                code /= PARTS.len();
                has_parent |= part == "..";
                path.push(part);
            }
            match normalize(&path) {
                Ok(normal) => {
                    assert!(!has_parent, "accepted: {path:?}");
                    assert!(normal.starts_with(base), "escaped: {path:?}");
                    assert!(normal.components().all(|part| part.as_os_str() != "."));
                }
                Err(error) => {
                    assert!(has_parent, "refused: {path:?}");
                    assert_eq!(error, SafeFsError::InvalidPath);
                }
            }
        }
    }
}

#[test]
fn covers_directories_created_after_startup_below_a_linked_root() {
    let tree = Tree::new();
    let real = tree.home.join("dotfiles").join("claude");
    let project = real.join("projects").join("-home-user-app");
    fs::create_dir_all(&project).expect("directory");
    let linked = tree.home.join(".claude-linked");
    symlink(&real, &linked).expect("symbolic link");
    let context = DenyContext {
        claude_config_dirs: vec![linked.clone()],
        ..tree.context()
    };
    let deny = DenyList::new(&context).expect("valid context");
    let gate = SafeFs::new(std::slice::from_ref(&linked), deny).expect("valid root");
    for dir in ["jobs", "state", "daemon", "shell-snapshots", "file-history"] {
        let secret = real.join(dir).join("secret.json");
        fs::create_dir_all(real.join(dir)).expect("directory");
        tree.write(&secret, SECRET);
        let name = format!("{dir}.jsonl");
        symlink(&secret, project.join(&name)).expect("symbolic link");
        let requested = linked.join("projects").join("-home-user-app").join(&name);
        tree.assert_refused(gate.open(&requested), SafeFsError::Denied);
    }
}

#[test]
fn resolves_the_deny_list_again_on_every_open() {
    let tree = Tree::new();
    let gate = tree.gate();
    let store = tree.home.join("dotfiles").join("aws");
    fs::create_dir_all(&store).expect("directory");
    tree.write(&store.join("credentials"), SECRET);
    // A dotfile manager links the directory after the gate was built.
    symlink(&store, tree.home.join(".aws")).expect("symbolic link");
    let link = tree.link("aws.jsonl", &store.join("credentials"));
    tree.assert_refused(gate.open(&link), SafeFsError::Denied);
}

#[test]
fn denies_the_secret_directories_of_the_gate_roots() {
    let tree = Tree::new();
    let context = DenyContext {
        claude_config_dirs: vec![tree.home.join(".claude-other")],
        ..tree.context()
    };
    let deny = DenyList::new(&context).expect("valid context");
    let gate = SafeFs::new(std::slice::from_ref(&tree.root), deny).expect("valid root");
    let link = tree.link("state.jsonl", &tree.root.join("state").join("run.json"));
    tree.assert_refused(gate.open(&link), SafeFsError::Denied);
}
