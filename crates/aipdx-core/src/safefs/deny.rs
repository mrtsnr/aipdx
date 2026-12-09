//! Paths that are never read, whatever root they sit under.
//!
//! Matching ignores letter case, so a differently cased spelling of a denied path is
//! denied as well. Every location is kept both as given and with its symbolic links
//! resolved, because the gate compares against the real path of the opened file.

use std::collections::HashSet;
use std::ffi::OsStr;
use std::fs;
use std::path::{Path, PathBuf};

use super::sys::{self, FileId};

/// Pseudo file systems of the kernel and devices.
const SYSTEM_DIRS: [&str; 3] = ["/proc", "/sys", "/dev"];
/// Key and cloud credential directories under the home directory.
const HOME_SECRET_DIRS: [&str; 3] = [".ssh", ".gnupg", ".aws"];
/// Default location of the identity profiles, relative to the home directory.
const DEFAULT_ANTHROPIC_CONFIG_DIR: &str = ".config/anthropic";
/// Directories of a Claude configuration root that hold no transcripts but may hold
/// secrets: running processes, background jobs, state, shell snapshots and file backups.
const CONFIG_SECRET_DIRS: [&str; 5] =
    ["daemon", "jobs", "state", "shell-snapshots", "file-history"];
/// The credential file of Claude Code, denied under any name of its directory.
const CREDENTIALS_FILE: &str = ".credentials.json";
/// Private keys, denied anywhere.
const KEY_FILE_SUFFIX: &str = ".key";
/// The application's own database, its journals and backups, inside its data directories.
const INDEX_FILE_PREFIX: &str = "index.db";

/// Locations the deny list is built from. The caller resolves them from the
/// environment, so the list itself stays free of global state.
#[derive(Clone, Default)]
pub struct DenyContext {
    /// The user's home directory.
    pub home: PathBuf,
    /// Every Claude configuration root (`~/.claude`, `CLAUDE_CONFIG_DIR`, `~/.config/claude`).
    pub claude_config_dirs: Vec<PathBuf>,
    /// `ANTHROPIC_CONFIG_DIR`; `None` means the default under the home directory.
    pub anthropic_config_dir: Option<PathBuf>,
    /// Data directories of the application, which hold `index.db*`.
    pub data_dirs: Vec<PathBuf>,
}

/// The deny list of the file-opening gate. Build it once at startup.
pub struct DenyList {
    dirs: Vec<PathBuf>,
    data_dirs: Vec<PathBuf>,
    identities: HashSet<FileId>,
}

impl DenyList {
    /// Builds the list and records the identity of each credential file that exists
    /// now, so a hard link to it is caught even after the original name is removed.
    pub fn new(context: &DenyContext) -> Self {
        let home = &context.home;
        let anthropic = context
            .anthropic_config_dir
            .clone()
            .unwrap_or_else(|| home.join(DEFAULT_ANTHROPIC_CONFIG_DIR));
        let mut dirs: Vec<PathBuf> = SYSTEM_DIRS.iter().map(PathBuf::from).collect();
        dirs.extend(HOME_SECRET_DIRS.iter().map(|dir| home.join(dir)));
        dirs.push(anthropic);
        for root in &context.claude_config_dirs {
            dirs.extend(CONFIG_SECRET_DIRS.iter().map(|dir| root.join(dir)));
        }
        let identities = context
            .claude_config_dirs
            .iter()
            .filter_map(|root| fs::metadata(root.join(CREDENTIALS_FILE)).ok())
            .filter_map(|meta| sys::facts(&meta).ok())
            .map(|facts| facts.id)
            .collect();
        Self {
            dirs: with_resolved(&dirs),
            data_dirs: with_resolved(&context.data_dirs),
            identities,
        }
    }

    /// Tells whether the path is denied. A path that is not valid UTF-8 cannot be
    /// compared without regard to case and is denied.
    pub fn denies(&self, path: &Path) -> bool {
        let Some(folded) = fold(path) else {
            return true;
        };
        let name = folded
            .file_name()
            .and_then(OsStr::to_str)
            .unwrap_or_default();
        name == CREDENTIALS_FILE
            || name.ends_with(KEY_FILE_SUFFIX)
            || self.dirs.iter().any(|dir| folded.starts_with(dir))
            || (name.starts_with(INDEX_FILE_PREFIX)
                && folded
                    .parent()
                    .is_some_and(|parent| self.data_dirs.iter().any(|dir| dir == parent)))
    }

    /// Tells whether the file is one of the credential files seen at startup.
    pub(crate) fn denies_identity(&self, id: FileId) -> bool {
        self.identities.contains(&id)
    }
}

/// Lower-cases a UTF-8 path; `None` for any other path.
fn fold(path: &Path) -> Option<PathBuf> {
    path.to_str().map(|text| PathBuf::from(text.to_lowercase()))
}

/// Folds each location as given and, where it exists, with its links resolved.
fn with_resolved(paths: &[PathBuf]) -> Vec<PathBuf> {
    paths
        .iter()
        .flat_map(|path| [Some(path.clone()), fs::canonicalize(path).ok()])
        .flatten()
        .filter_map(|path| fold(&path))
        .collect()
}

#[cfg(all(test, unix))]
mod tests {
    use std::fs;
    use std::os::unix::fs::symlink;
    use std::path::{Path, PathBuf};

    use tempfile::TempDir;

    use super::{DenyContext, DenyList};

    /// A home directory with a Claude configuration root and a data directory.
    struct Home {
        _dir: TempDir,
        home: PathBuf,
    }

    impl Home {
        fn new() -> Self {
            let dir = tempfile::tempdir().expect("temporary directory");
            let home = dir.path().canonicalize().expect("canonical").join("home");
            fs::create_dir_all(&home).expect("home directory");
            Self { _dir: dir, home }
        }

        fn root(&self) -> PathBuf {
            self.home.join(".claude")
        }

        fn data(&self) -> PathBuf {
            self.home.join("data")
        }

        fn context(&self) -> DenyContext {
            DenyContext {
                home: self.home.clone(),
                claude_config_dirs: vec![self.root()],
                anthropic_config_dir: None,
                data_dirs: vec![self.data()],
            }
        }
    }

    fn assert_all(deny: &DenyList, paths: &[PathBuf], denied: bool) {
        for path in paths {
            assert_eq!(deny.denies(path), denied, "{path:?}");
        }
    }

    #[test]
    fn covers_every_listed_location() {
        let fixture = Home::new();
        let deny = DenyList::new(&fixture.context());
        let (home, root, data) = (&fixture.home, fixture.root(), fixture.data());
        let denied = [
            root.join(".credentials.json"),
            home.join("work").join(".credentials.json"),
            home.join("certs").join("server.key"),
            home.join(".ssh").join("config"),
            home.join(".gnupg").join("pubring.kbx"),
            home.join(".aws").join("credentials"),
            home.join(".config").join("anthropic").join("profile.json"),
            root.join("daemon").join("pid"),
            root.join("jobs").join("job.json"),
            root.join("state").join("run.json"),
            root.join("shell-snapshots").join("snap.sh"),
            root.join("file-history").join("f.txt"),
            data.join("index.db"),
            data.join("index.db-wal"),
            data.join("index.db.bak-1"),
            PathBuf::from("/proc/self/environ"),
            PathBuf::from("/sys/class/drm"),
            PathBuf::from("/dev/null"),
        ];
        assert_all(&deny, &denied, true);
        let allowed = [
            root.join("projects").join("-home-user-app").join("a.jsonl"),
            home.join("work").join("state").join("run.json"),
            home.join("work").join("index.db"),
            home.join(".sshx").join("notes"),
            home.join("monkey"),
        ];
        assert_all(&deny, &allowed, false);
    }

    #[test]
    fn ignores_letter_case() {
        let fixture = Home::new();
        let deny = DenyList::new(&fixture.context());
        let home = &fixture.home;
        let spellings = [
            home.join("work").join(".CREDENTIALS.json"),
            home.join("certs").join("SERVER.KEY"),
            // The Kelvin sign lower-cases to a plain `k`.
            home.join("certs").join("server.\u{212a}ey"),
            home.join(".SSH").join("id_rsa"),
            fixture.root().join("State").join("run.json"),
            fixture.data().join("INDEX.DB"),
        ];
        assert_all(&deny, &spellings, true);
    }

    #[test]
    fn denies_paths_that_are_not_utf8() {
        use std::ffi::OsStr;
        use std::os::unix::ffi::OsStrExt;

        let fixture = Home::new();
        let deny = DenyList::new(&fixture.context());
        assert!(deny.denies(&fixture.home.join(OsStr::from_bytes(b"\xff.jsonl"))));
    }

    #[test]
    fn follows_a_linked_configuration_root() {
        let fixture = Home::new();
        let dotfiles = fixture.home.join("dotfiles").join("claude");
        fs::create_dir_all(dotfiles.join("state")).expect("directory");
        let linked = fixture.home.join(".claude-linked");
        symlink(&dotfiles, &linked).expect("symbolic link");
        let context = DenyContext {
            claude_config_dirs: vec![linked],
            ..fixture.context()
        };
        let deny = DenyList::new(&context);
        assert!(deny.denies(&dotfiles.join("state").join("run.json")));
    }

    #[test]
    fn custom_anthropic_directory_replaces_the_default() {
        let fixture = Home::new();
        let custom = fixture.home.join("profiles");
        let context = DenyContext {
            anthropic_config_dir: Some(custom.clone()),
            ..fixture.context()
        };
        let deny = DenyList::new(&context);
        assert!(deny.denies(&custom.join("a.json")));
        let default = fixture
            .home
            .join(".config")
            .join("anthropic")
            .join("a.json");
        assert!(!deny.denies(Path::new(&default)));
    }
}
