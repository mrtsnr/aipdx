//! Paths that are never read, whatever root they sit under.
//!
//! Matching ignores letter case and the Unicode normalization form, so a differently
//! cased or differently composed spelling of a denied path is denied as well. Every location is kept as given and with the symbolic links of its
//! longest existing part resolved, because the gate compares against real paths. The
//! gate resolves the locations again on every open, so a location that is created or
//! linked elsewhere after startup is covered too.

use std::collections::HashSet;
use std::ffi::OsStr;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};

use unicode_normalization::UnicodeNormalization;

use super::sys::{self, FileId};
use super::walk::Hop;
use super::{SafeFsError, normalize};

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
/// environment, so the list itself stays free of global state. Every path must be
/// absolute and free of `..`; an empty `anthropic_config_dir` counts as unset.
#[derive(Clone)]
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
    locations: Vec<PathBuf>,
    data_dirs: Vec<PathBuf>,
    config_dirs: Vec<PathBuf>,
    patterns: Patterns,
    identities: Mutex<HashSet<FileId>>,
}

/// The deny list with its locations resolved at one moment.
pub(super) struct Patterns {
    dirs: Vec<PathBuf>,
    data_dirs: Vec<PathBuf>,
}

impl DenyList {
    /// Builds the list and records the identity of each credential file that exists
    /// now, so a hard link to it is caught even after the original name is removed.
    /// The gate records them again on every open.
    ///
    /// # Errors
    /// [`SafeFsError::InvalidContext`] when a path of the context is relative,
    /// contains `..` or is not UTF-8, or when no configuration root or no data
    /// directory is given: a list built from such a context would miss locations.
    pub fn new(context: &DenyContext) -> Result<Self, SafeFsError> {
        let home = checked(&context.home)?;
        let anthropic = match &context.anthropic_config_dir {
            Some(dir) if !dir.as_os_str().is_empty() => checked(dir)?,
            _ => home.join(DEFAULT_ANTHROPIC_CONFIG_DIR),
        };
        let config_dirs = checked_all(&context.claude_config_dirs)?;
        let data_dirs = checked_all(&context.data_dirs)?;
        let mut locations: Vec<PathBuf> = SYSTEM_DIRS.iter().map(PathBuf::from).collect();
        locations.extend(HOME_SECRET_DIRS.iter().map(|dir| home.join(dir)));
        locations.push(anthropic);
        let mut list = Self {
            locations,
            data_dirs,
            config_dirs: Vec::new(),
            patterns: Patterns::empty(),
            identities: Mutex::new(HashSet::new()),
        };
        list.add_config_dirs(&config_dirs);
        Ok(list)
    }

    /// Tells whether the path is denied, with the locations as resolved when the list
    /// was built. A path that is not valid UTF-8 cannot be compared without regard to
    /// case and is denied.
    pub fn denies(&self, path: &Path) -> bool {
        self.patterns.denies(path)
    }

    /// Adds configuration roots, such as the roots the gate reads transcripts from.
    /// Each path must already be checked by the caller.
    pub(super) fn add_config_dirs(&mut self, roots: &[PathBuf]) {
        for root in roots {
            if !self.config_dirs.contains(root) {
                self.config_dirs.push(root.clone());
                let dirs = CONFIG_SECRET_DIRS.iter().map(|dir| root.join(dir));
                self.locations.extend(dirs);
            }
        }
        self.observe_credentials();
        self.patterns = self.resolve();
    }

    /// Records the identity of the credential file of every configuration root as it
    /// is now. Identities are never forgotten: a replaced credential file lives on
    /// under any hard link made to it while it was current.
    pub(super) fn observe_credentials(&self) {
        let seen: Vec<FileId> = self
            .config_dirs
            .iter()
            .filter_map(|root| fs::metadata(root.join(CREDENTIALS_FILE)).ok())
            .filter_map(|meta| sys::facts(&meta).ok())
            .map(|facts| facts.id)
            .collect();
        self.identities().extend(seen);
    }

    /// Resolves every location now.
    pub(super) fn resolve(&self) -> Patterns {
        Patterns {
            dirs: with_resolved(&self.locations),
            data_dirs: with_resolved(&self.data_dirs),
        }
    }

    /// Tells whether the file is one of the credential files recorded so far.
    pub(crate) fn denies_identity(&self, id: FileId) -> bool {
        self.identities().contains(&id)
    }

    /// The recorded identities. A panic elsewhere cannot leave the set half written,
    /// so a poisoned lock is still usable.
    fn identities(&self) -> MutexGuard<'_, HashSet<FileId>> {
        self.identities
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }
}

impl Patterns {
    const fn empty() -> Self {
        Self {
            dirs: Vec::new(),
            data_dirs: Vec::new(),
        }
    }

    /// Tells whether the path is denied. See [`DenyList::denies`].
    pub(super) fn denies(&self, path: &Path) -> bool {
        let Some(folded) = fold(path) else {
            return true;
        };
        let name = folded
            .file_name()
            .and_then(OsStr::to_str)
            .unwrap_or_default();
        name == CREDENTIALS_FILE
            || name.ends_with(KEY_FILE_SUFFIX)
            || self.in_denied_dir(&folded)
            || (name.starts_with(INDEX_FILE_PREFIX)
                && folded
                    .parent()
                    .is_some_and(|parent| self.data_dirs.iter().any(|dir| dir == parent)))
    }

    /// Tells whether a location met while resolving a path is denied. A directory
    /// passed through is matched against the denied directories only: the name
    /// rules are for files, and a link is judged like the file it stands for.
    pub(super) fn denies_hop(&self, path: &Path, hop: Hop) -> bool {
        match hop {
            Hop::Directory => fold(path).is_none_or(|folded| self.in_denied_dir(&folded)),
            Hop::Link | Hop::End => self.denies(path),
        }
    }

    fn in_denied_dir(&self, folded: &Path) -> bool {
        self.dirs.iter().any(|dir| folded.starts_with(dir))
    }
}

/// Tells whether two paths name the same location under the matching rules of the
/// deny list.
pub(super) fn same_location(left: &Path, right: &Path) -> bool {
    fold(left).is_some_and(|left| Some(left) == fold(right))
}

/// Checks the form of a context path.
fn checked(path: &Path) -> Result<PathBuf, SafeFsError> {
    normalize(path).map_err(|_| SafeFsError::InvalidContext)
}

/// Checks a list of context paths, which must not be empty.
fn checked_all(paths: &[PathBuf]) -> Result<Vec<PathBuf>, SafeFsError> {
    if paths.is_empty() {
        return Err(SafeFsError::InvalidContext);
    }
    paths.iter().map(|path| checked(path)).collect()
}

/// Brings a UTF-8 path to the one form used for matching: decomposed, lower-cased,
/// then composed again (NFC); `None` for any other path.
fn fold(path: &Path) -> Option<PathBuf> {
    path.to_str().map(|text| {
        let lower = text.nfd().collect::<String>().to_lowercase();
        PathBuf::from(lower.nfc().collect::<String>())
    })
}

/// Folds each location as given and with the links of its longest existing part
/// resolved; the part that does not exist yet is appended as written.
fn with_resolved(paths: &[PathBuf]) -> Vec<PathBuf> {
    let mut folded: Vec<PathBuf> = paths
        .iter()
        .flat_map(|path| [Some(path.clone()), resolve_existing(path)])
        .flatten()
        .filter_map(|path| fold(&path))
        .collect();
    folded.sort_unstable();
    folded.dedup();
    folded
}

/// Resolves the longest existing part of an absolute path.
fn resolve_existing(path: &Path) -> Option<PathBuf> {
    let mut missing = Vec::new();
    let mut existing = path;
    loop {
        if let Ok(real) = fs::canonicalize(existing) {
            let joined = missing
                .iter()
                .rev()
                .fold(real, |path, name| path.join(name));
            return Some(joined);
        }
        missing.push(existing.file_name()?);
        existing = existing.parent()?;
    }
}

#[cfg(all(test, unix))]
mod tests {
    use std::fs;
    use std::os::unix::fs::symlink;
    use std::path::{Path, PathBuf};

    use tempfile::TempDir;

    use super::{DenyContext, DenyList, SafeFsError};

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

        fn deny(&self) -> DenyList {
            build(&self.context())
        }
    }

    fn build(context: &DenyContext) -> DenyList {
        DenyList::new(context).expect("valid context")
    }

    fn assert_all(deny: &DenyList, paths: &[PathBuf], denied: bool) {
        for path in paths {
            assert_eq!(deny.denies(path), denied, "{path:?}");
        }
    }

    #[test]
    fn covers_every_listed_location() {
        let fixture = Home::new();
        let deny = fixture.deny();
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
        let deny = fixture.deny();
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
    fn ignores_the_unicode_normalization_form() {
        let fixture = Home::new();
        let composed = fixture.home.join("m\u{00fc}ller");
        let decomposed = fixture.home.join("mu\u{0308}ller");
        for (given, asked) in [(&composed, &decomposed), (&decomposed, &composed)] {
            let context = DenyContext {
                home: given.clone(),
                claude_config_dirs: vec![given.join(".claude")],
                ..fixture.context()
            };
            let deny = build(&context);
            assert!(deny.denies(&asked.join(".ssh").join("config")));
            assert!(deny.denies(&asked.join(".claude").join("state").join("run.json")));
            // Upper case and decomposition together.
            assert!(deny.denies(&fixture.home.join("MU\u{0308}LLER").join(".ssh").join("x")));
        }
    }

    #[test]
    fn denies_paths_that_are_not_utf8() {
        use std::ffi::OsStr;
        use std::os::unix::ffi::OsStrExt;

        let fixture = Home::new();
        let deny = fixture.deny();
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
        let deny = build(&context);
        assert!(deny.denies(&dotfiles.join("state").join("run.json")));
        // Directories that do not exist yet are covered below the resolved root.
        assert!(deny.denies(&dotfiles.join("jobs").join("job.json")));
        assert!(deny.denies(&dotfiles.join("daemon").join("pid")));
    }

    #[test]
    fn custom_anthropic_directory_replaces_the_default() {
        let fixture = Home::new();
        let custom = fixture.home.join("profiles");
        let context = DenyContext {
            anthropic_config_dir: Some(custom.clone()),
            ..fixture.context()
        };
        let deny = build(&context);
        assert!(deny.denies(&custom.join("a.json")));
        let default = fixture
            .home
            .join(".config")
            .join("anthropic")
            .join("a.json");
        assert!(!deny.denies(Path::new(&default)));
    }

    #[test]
    fn an_empty_anthropic_directory_counts_as_unset() {
        let fixture = Home::new();
        let context = DenyContext {
            anthropic_config_dir: Some(PathBuf::new()),
            ..fixture.context()
        };
        let deny = build(&context);
        let profile = fixture
            .home
            .join(".config")
            .join("anthropic")
            .join("a.json");
        assert!(deny.denies(&profile));
        let transcript = fixture.root().join("projects").join("p").join("a.jsonl");
        assert!(!deny.denies(&transcript));
    }

    #[test]
    fn refuses_an_incomplete_or_relative_context() {
        let fixture = Home::new();
        let relative = PathBuf::from("home");
        let parent = fixture.home.join("..").join("home");
        let contexts = [
            DenyContext {
                home: PathBuf::new(),
                ..fixture.context()
            },
            DenyContext {
                home: relative.clone(),
                ..fixture.context()
            },
            DenyContext {
                home: parent.clone(),
                ..fixture.context()
            },
            DenyContext {
                claude_config_dirs: Vec::new(),
                ..fixture.context()
            },
            DenyContext {
                claude_config_dirs: vec![fixture.root(), relative.clone()],
                ..fixture.context()
            },
            DenyContext {
                data_dirs: Vec::new(),
                ..fixture.context()
            },
            DenyContext {
                data_dirs: vec![parent],
                ..fixture.context()
            },
            DenyContext {
                anthropic_config_dir: Some(relative),
                ..fixture.context()
            },
        ];
        for context in &contexts {
            assert_eq!(
                DenyList::new(context).err(),
                Some(SafeFsError::InvalidContext)
            );
        }
    }
}
