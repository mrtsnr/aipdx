//! Tests of the file-opening gate on synthetic trees in temporary directories.

use std::fs::{self, File};
use std::io::Read;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use tempfile::TempDir;

use super::{
    DEFAULT_MAX_FILE_BYTES, DenyContext, DenyList, MAX_NAME_BYTES, MAX_PATH_BYTES, SafeFs,
    SafeFsError, normalize,
};

const CONTENT: &[u8] = b"{\"type\":\"user\"}\n";
const SECRET: &[u8] = b"secret-canary-6d1e";
const SESSION: &str = "a.jsonl";
/// Long enough for a blocked open to show up as a failure instead of a hung test.
const OPEN_TIMEOUT: Duration = Duration::from_secs(5);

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
        let dir = tempfile::tempdir().expect("temporary directory");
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
    fn assert_refused(
        &self,
        result: Result<super::OpenedFile, SafeFsError>,
        expected: SafeFsError,
    ) {
        let error = result.expect_err("the gate must refuse");
        assert_eq!(error, expected);
        let shown = format!("{error} {error:?}");
        let home = self.home.to_str().expect("UTF-8 path");
        assert!(
            !shown.contains(home) && !shown.contains(SESSION),
            "path in: {shown}"
        );
    }
}

fn read_all(file: &File) -> Vec<u8> {
    let mut content = Vec::new();
    (&*file).read_to_end(&mut content).expect("readable");
    content
}

fn make_fifo(path: &Path) {
    let status = Command::new("mkfifo")
        .arg(path)
        .status()
        .expect("mkfifo runs");
    assert!(status.success());
}

/// Runs an open in a thread so that a blocking open fails the test.
fn open_with_timeout(
    open: impl FnOnce() -> Result<super::OpenedFile, SafeFsError> + Send + 'static,
) -> Result<super::OpenedFile, SafeFsError> {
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
    assert_eq!(read_all(opened.file()), CONTENT);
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
fn follows_links_to_files_that_are_not_denied() {
    let tree = Tree::new();
    let gate = tree.gate();
    let target = tree.home.join("outside").join("notes.jsonl");
    tree.link("chain-2.jsonl", &target);
    let link = tree.link("chain-1.jsonl", &tree.in_project("chain-2.jsonl"));
    let opened = gate.open(&link).expect("a linked source is read");
    assert!(opened.via_symlink());
    assert_eq!(opened.real_path(), target);
    assert_eq!(read_all(opened.file()), CONTENT);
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
    // A device opened behind the early checks is refused on the handle itself.
    let device = Path::new("/dev/null");
    let patterns = gate.deny.resolve();
    tree.assert_refused(
        gate.open_checked(device, device, &patterns),
        SafeFsError::NotRegularFile,
    );
}

#[test]
fn decides_on_the_opened_file_when_the_path_is_swapped_for_a_link() {
    let tree = Tree::new();
    let gate = tree.gate();
    let path = tree.in_project(SESSION);
    let patterns = gate.deny.resolve();
    let checked = SafeFs::check_resolved(&path, &patterns).expect("regular transcript");
    fs::remove_file(&path).expect("remove");
    symlink(tree.home.join(".ssh").join("id_ed25519"), &path).expect("swap");
    tree.assert_refused(
        gate.open_checked(&path, &checked, &patterns),
        SafeFsError::Denied,
    );
}

#[test]
fn does_not_block_when_the_path_is_swapped_for_a_fifo() {
    let tree = Tree::new();
    let path = tree.in_project(SESSION);
    let gate = tree.gate();
    let patterns = gate.deny.resolve();
    let checked = SafeFs::check_resolved(&path, &patterns).expect("regular transcript");
    fs::remove_file(&path).expect("remove");
    make_fifo(&path);
    let result = open_with_timeout(move || gate.open_checked(&path, &checked, &patterns));
    tree.assert_refused(result, SafeFsError::NotRegularFile);
}

#[test]
fn refuses_unreadable_files() {
    let tree = Tree::new();
    let path = tree.in_project("locked.jsonl");
    tree.write(&path, CONTENT);
    fs::set_permissions(&path, fs::Permissions::from_mode(0o000)).expect("chmod");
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
    let link = tree.link("environ.jsonl", Path::new("/proc/self/environ"));
    tree.assert_refused(tree.gate().open(&link), SafeFsError::Denied);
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
