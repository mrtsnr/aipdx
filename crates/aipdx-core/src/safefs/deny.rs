//! Paths that are never read, whatever root they sit under.
//!
//! Matching ignores letter case and the Unicode normalization form, so a differently
//! cased or differently composed spelling of a denied path is denied as well. Every
//! location is kept as given and with the symbolic links of its longest existing part
//! resolved, because the gate compares against real paths. The gate resolves the
//! locations again on every open, so a location that is created or linked elsewhere
//! after startup is covered too.
//!
//! The list goes beyond the files Claude Code keeps: it also covers common credential,
//! token, history and browser locations, because a link in a transcript directory
//! could otherwise lead the gate to any of them.
//!
//! The denied directories are scanned, links followed, when the list is built and
//! whenever the gate is asked to observe them again: the real paths that links there
//! lead to are denied as well, and the identities of the files found are recorded, so
//! the stored copy of a secret that a dotfile manager links into a denied directory is
//! refused by path and under any hard link.
//!
//! Identities are kept for the lifetime of the process and forgotten when the
//! application starts again. They go to three bounded sets: the credential files, the
//! key and token stores with the identity profiles, and the directories that change
//! all the time (browser profiles, the state directories of Claude). A full set forgets
//! the identity that went unseen longest; a file still in place is seen again by every
//! observation, so what goes first is the identity of a file removed or moved away.
//! The sets are separate so that the directories that change all the time cannot push
//! the identities of the stores and credential files out. As a result, a hard link
//! left to a secret whose original name was removed is no longer recognised once its
//! set has seen as many other identities as its limit after the secret was last seen,
//! nor after the application starts again.

use std::collections::HashMap;
use std::fs;
use std::path::{MAIN_SEPARATOR_STR, Path, PathBuf, is_separator};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Instant;

use unicode_normalization::UnicodeNormalization;

use super::identity::Identities;
use super::scan::{self, MAX_SCAN_ENTRIES};
use super::source::SourceKind;
use super::sys::{self, FileId};
use super::walk::Hop;
use super::{SafeFsError, normalize};

// The deny list, one class per constant. Everything at or below a listed location
// is denied; the name rules apply to the name of a file in any directory. Names are
// written in the matching form: lower case, composed.

/// Kernel and device pseudo file systems.
pub(super) const SYSTEM_DIRS: &[&str] = &["/proc", "/sys", "/dev"];
/// Keys, keyrings and password stores, relative to the home directory.
const HOME_KEY_STORES: &[&str] = &[
    ".ssh",
    ".gnupg",
    ".password-store",
    ".local/share/keyrings",
    ".local/share/kwalletd",
    "Library/Keychains",
];
/// Cloud, cluster, container, code hosting and Git credentials, relative to the home
/// directory.
const HOME_TOKEN_STORES: &[&str] = &[
    ".aws",
    ".azure",
    ".config/gcloud",
    ".kube",
    ".docker",
    ".config/gh",
    ".config/git/credentials",
];
/// Browser profiles, which hold cookies, saved passwords and session tokens, relative
/// to the home directory (Linux, Flatpak and Snap, macOS, Windows).
const HOME_BROWSER_PROFILES: &[&str] = &[
    ".mozilla",
    ".librewolf",
    ".config/google-chrome",
    ".config/google-chrome-beta",
    ".config/google-chrome-unstable",
    ".config/chromium",
    ".config/BraveSoftware",
    ".config/microsoft-edge",
    ".config/vivaldi",
    ".config/opera",
    ".local/share/epiphany",
    ".var/app/org.mozilla.firefox",
    ".var/app/com.google.Chrome",
    ".var/app/org.chromium.Chromium",
    ".var/app/com.brave.Browser",
    ".var/app/com.microsoft.Edge",
    "snap/firefox",
    "snap/chromium",
    "Library/Application Support/Google/Chrome",
    "Library/Application Support/Chromium",
    "Library/Application Support/BraveSoftware",
    "Library/Application Support/Microsoft Edge",
    "Library/Application Support/Firefox",
    "Library/Safari",
    "Library/Cookies",
    "AppData/Local/Google/Chrome/User Data",
    "AppData/Local/Microsoft/Edge/User Data",
    "AppData/Local/BraveSoftware",
    "AppData/Roaming/Mozilla/Firefox",
];
/// Default location of the Claude identity profiles, relative to the home directory;
/// `ANTHROPIC_CONFIG_DIR` replaces it.
const DEFAULT_ANTHROPIC_CONFIG_DIR: &str = ".config/anthropic";
/// Directories of a Claude configuration root that hold no transcripts but may hold
/// secrets: running processes, background jobs, state, shell snapshots and file backups.
const CONFIG_SECRET_DIRS: &[&str] = &["daemon", "jobs", "state", "shell-snapshots", "file-history"];
/// File names denied anywhere: token files of Git and package registries, and the
/// histories of shells, interpreters, database clients and Claude prompts.
const SECRET_NAMES: &[&str] = &[
    ".netrc",
    "_netrc",
    ".git-credentials",
    ".npmrc",
    ".pypirc",
    ".bash_history",
    ".zsh_history",
    ".zhistory",
    ".sh_history",
    ".histfile",
    "fish_history",
    ".python_history",
    ".node_repl_history",
    ".psql_history",
    ".mysql_history",
    ".sqlite_history",
    "history.jsonl",
];
/// Name prefixes denied anywhere: the Claude credential file with any backup or
/// temporary suffix (`.bak`, `~`, `.old`, `.tmp` and others), and the corrupted copies
/// of the Claude state file, which the application only lists.
const SECRET_NAME_PREFIXES: &[&str] = &[CREDENTIALS_FILE, ".claude.json.corrupted"];
/// Name suffixes denied anywhere: private keys and certificate bundles.
const SECRET_NAME_SUFFIXES: &[&str] = &[".key", ".pem", ".p12", ".pfx"];
/// OpenSSH private keys are named `id_<type>`, with any suffix but no extension; the
/// public halves end in `.pub`.
const SSH_KEY_PREFIX: &str = "id_";
/// The application's own database, its journals and backups, inside its data directories.
const INDEX_FILE_PREFIX: &str = "index.db";

/// The credential file of Claude Code; its identity is recorded as well.
const CREDENTIALS_FILE: &str = ".credentials.json";
/// Most credential file identities kept: one per replacement of the file, which
/// happens when a token is refreshed.
const MAX_CREDENTIAL_IDENTITIES: usize = 4096;
/// Full scans of the secret stores whose files their identity set has room for: the
/// identities of files that are gone stay in it until room is needed, so a hard link
/// to a removed secret is recognised until the stores have been renewed this many
/// times over.
const STORE_SCANS_KEPT: usize = 16;
/// Bounds of the identity sets.
///
/// A set records every identity an observation finds before it forgets those past its
/// bound, so for a moment it holds up to one observation more. The hash map behind a
/// set never gives back the room it has grown. The set of the secret stores is the
/// largest: 14 stores of up to 512 files each, kept for 16 scans, make 114 688
/// identities, exactly what a table of 2^17 slots holds, so the first observation past
/// the bound doubles the table. Entries removed later leave marks that use up its room,
/// and as the set fills more than half of that table, files that keep changing make
/// it double once more instead of being cleaned in place. In a table of 2^19 slots the
/// set fills less than half, so it grows no further. A slot takes 56 bytes and a
/// control byte on 64-bit Linux: about 15 MB after the first doubling and about 30 MB
/// after the second for this set, kept until the application stops. While a table
/// doubles, the old one stays beside the new one for a moment: about 45 MB at the
/// second doubling. These figures follow from how the hash map of the standard
/// library grows today, which it does not promise; the tests of the bounds fail when
/// that changes.
const LIMITS: Limits = Limits {
    credentials: MAX_CREDENTIAL_IDENTITIES,
    per_store: MAX_SCAN_ENTRIES * STORE_SCANS_KEPT,
    per_changing_dir: MAX_SCAN_ENTRIES,
};

/// Bounds of the identity sets of a deny list; past its bound a set forgets the
/// identities unseen longest. Each scan looks at most at [`MAX_SCAN_ENTRIES`] files
/// below one location.
#[derive(Clone, Copy, Debug)]
pub(super) struct Limits {
    /// Credential file identities.
    pub(super) credentials: usize,
    /// Identities per secret store (key and token stores, identity profiles).
    pub(super) per_store: usize,
    /// Identities per directory that changes all the time (browser profiles, Claude
    /// state).
    pub(super) per_changing_dir: usize,
}

/// Locations the deny list is built from. The caller resolves them from the
/// environment, so the list itself stays free of global state. Every path must be
/// absolute, free of `..`, UTF-8, at most 4096 bytes long with no name over 255 bytes,
/// and not the file system root; at least one configuration root and one data
/// directory must be given. [`DenyList::new`] refuses any other context. An empty
/// `anthropic_config_dir` counts as unset.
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
    /// Key and token stores and identity profiles: their files change seldom, and
    /// their identity set has room for many full scans.
    stores: Vec<PathBuf>,
    /// Browser profiles and the secret directories of the configuration roots: their
    /// files change all the time, so the path rule protects them, and their identities
    /// have a set of their own with room for one full scan.
    changing_dirs: Vec<PathBuf>,
    data_dirs: Vec<PathBuf>,
    config_dirs: Vec<PathBuf>,
    limits: Limits,
    credentials: Mutex<Identities>,
    targets: Mutex<Targets>,
}

/// What the scans of the denied directories found.
struct Targets {
    /// Real paths that links in denied directories lead to, as of the last scan, in
    /// the matching form.
    paths: Vec<String>,
    /// Identities of the files found in the secret stores, as many as fit.
    stores: Identities,
    /// Identities of the files found in the changing directories lately.
    changing: Identities,
}

/// The deny list with its locations resolved at one moment, in the matching form.
pub(super) struct Patterns {
    dirs: Vec<String>,
    data_dirs: Vec<String>,
}

impl DenyList {
    /// Builds the list, scans the denied directories and records the identity of each
    /// credential file that exists now, so a hard link to it is caught even after the
    /// original name is removed. The gate records the credential files again on every
    /// open.
    ///
    /// # Errors
    /// [`SafeFsError::InvalidContext`] when the context does not meet the conditions
    /// of [`DenyContext`]: a list built from such a context would miss locations or
    /// deny everything.
    pub fn new(context: &DenyContext) -> Result<Self, SafeFsError> {
        Self::with_limits(context, LIMITS)
    }

    /// [`Self::new`] with the given bounds of the identity sets.
    pub(super) fn with_limits(context: &DenyContext, limits: Limits) -> Result<Self, SafeFsError> {
        let home = checked(&context.home)?;
        let anthropic = match &context.anthropic_config_dir {
            Some(dir) if !dir.as_os_str().is_empty() => checked(dir)?,
            _ => home.join(DEFAULT_ANTHROPIC_CONFIG_DIR),
        };
        let config_dirs = checked_all(&context.claude_config_dirs)?;
        let data_dirs = checked_all(&context.data_dirs)?;
        let in_home = |dirs: &[&str]| dirs.iter().map(|dir| home.join(dir)).collect::<Vec<_>>();
        let mut stores = in_home(&[HOME_KEY_STORES, HOME_TOKEN_STORES].concat());
        stores.push(anthropic);
        let stores_limit = stores.len() * limits.per_store;
        let mut list = Self {
            stores,
            changing_dirs: in_home(HOME_BROWSER_PROFILES),
            data_dirs,
            config_dirs: Vec::new(),
            limits,
            credentials: Mutex::new(Identities::new(limits.credentials)),
            targets: Mutex::new(Targets {
                paths: Vec::new(),
                stores: Identities::new(stores_limit),
                changing: Identities::new(0),
            }),
        };
        list.add_config_dirs(&config_dirs);
        Ok(list)
    }

    /// Tells whether the path is denied by its path alone, with the locations resolved
    /// now: the same decision the gate takes for each location on the way to a file.
    /// Each call resolves the locations, which costs about as much as an open; the
    /// gate also checks file identities and source names, which a path alone cannot
    /// tell. The path is checked and its `.` components and repeated separators are
    /// dropped first, as the gate does with a requested path. A path that cannot be
    /// normalized is denied: one that is relative, contains `..`, is too long or is
    /// not valid UTF-8, which cannot be compared without regard to case. A path that
    /// ends in a separator or a `.` component is judged without it, although the gate
    /// refuses such a request as one for a directory.
    pub fn denies(&self, path: &Path) -> bool {
        let Ok(path) = normalize(path) else {
            return true;
        };
        self.resolve().denies(&path)
    }

    /// Adds configuration roots, such as the roots the gate reads transcripts from,
    /// and scans the denied directories again when a root is new. Each path must
    /// already be checked by the caller.
    pub(super) fn add_config_dirs(&mut self, roots: &[PathBuf]) {
        let mut added = false;
        for root in roots {
            if !self.config_dirs.contains(root) {
                self.config_dirs.push(root.clone());
                let dirs = CONFIG_SECRET_DIRS.iter().map(|dir| root.join(dir));
                self.changing_dirs.extend(dirs);
                added = true;
            }
        }
        let changing_limit = self.changing_dirs.len() * self.limits.per_changing_dir;
        self.targets().changing.set_limit(changing_limit);
        if added {
            self.observe_denied_files();
        } else {
            self.observe_credentials();
        }
    }

    /// Scans the denied directories, links followed, and records the credential files.
    /// Links that lead to a source directory of a configuration root, or to a directory
    /// above one such as the root itself, are skipped: denying them would deny every
    /// source. A source directory counts at its real path too, as when it is a link to
    /// a store. A link to a file or a directory inside a source directory is followed
    /// like any other: what a denied directory links to is taken for a secret, even
    /// where sources live. The identities of the files it leads to are recorded and
    /// outlive the link: once the link is removed its target is no longer denied by
    /// path, but those files stay refused, as long as they keep their identity, until
    /// their set forgets them or the application starts again.
    pub(super) fn observe_denied_files(&self) {
        let sources: Vec<PathBuf> = self
            .config_dirs
            .iter()
            .flat_map(|root| [Some(root.clone()), fs::canonicalize(root).ok()])
            .flatten()
            .flat_map(|root| {
                SourceKind::ALL
                    .iter()
                    .map(move |kind| root.join(kind.dir()))
            })
            .flat_map(|dir| [fs::canonicalize(&dir).ok(), Some(dir)])
            .flatten()
            .collect();
        let keep_out = |path: &Path| sources.iter().any(|dir| dir.starts_with(path));
        let stores = scan::scan(&as_paths(&self.stores), keep_out);
        let changing = scan::scan(&as_paths(&self.changing_dirs), keep_out);
        let found = stores.targets.iter().chain(&changing.targets);
        let mut paths: Vec<String> = found.filter_map(|path| fold(path)).collect();
        paths.sort_unstable();
        paths.dedup();
        let now = Instant::now();
        let mut targets = self.targets();
        targets.paths = paths;
        targets.stores.record(stores.ids, now);
        targets.changing.record(changing.ids, now);
        drop(targets);
        self.observe_credentials();
    }

    /// Records the identity of the credential file of every configuration root as it
    /// is now. A replaced credential file lives on under any hard link made to it
    /// while it was current, so its identity is kept after it is replaced, until the
    /// set needs its room; the identity includes the birth time, so a new file that
    /// reuses its inode number is not taken for it.
    pub(super) fn observe_credentials(&self) {
        let seen: Vec<FileId> = self
            .config_dirs
            .iter()
            .filter_map(|root| fs::metadata(root.join(CREDENTIALS_FILE)).ok())
            .filter_map(|meta| sys::facts(&meta).ok())
            .map(|facts| facts.id)
            .collect();
        self.credentials().record(seen, Instant::now());
    }

    /// Resolves every location now; the link targets of the last scan join them.
    pub(super) fn resolve(&self) -> Patterns {
        let mut known = HashMap::new();
        let system = SYSTEM_DIRS.iter().map(Path::new);
        let locations = system.chain(self.scanned().map(PathBuf::as_path));
        let mut dirs = with_resolved(locations, &mut known);
        dirs.extend(self.targets().paths.iter().cloned());
        dirs.sort_unstable();
        dirs.dedup();
        Patterns {
            dirs,
            data_dirs: with_resolved(self.data_dirs.iter().map(PathBuf::as_path), &mut known),
        }
    }

    /// Tells whether the file is a credential file or a file of a denied directory
    /// recorded so far.
    pub(crate) fn denies_identity(&self, id: FileId) -> bool {
        // The credential lock is released before the target lock is taken: like every
        // method here this holds one lock at a time, so no lock order has to be kept.
        if self.credentials().contains(id) {
            return true;
        }
        let targets = self.targets();
        targets.stores.contains(id) || targets.changing.contains(id)
    }

    /// Records a credential file identity as if a scan had found it.
    #[cfg(all(test, unix))]
    pub(super) fn remember_credential(&self, id: FileId) {
        self.credentials().record([id], Instant::now());
    }

    /// Records the identity of a file of a secret store as if a scan had found it.
    #[cfg(all(test, unix))]
    pub(super) fn remember_store_file(&self, id: FileId) {
        self.targets().stores.record([id], Instant::now());
    }

    /// Most identities each set keeps: credential files, secret stores, changing
    /// directories.
    #[cfg(all(test, unix))]
    pub(super) fn identity_limits(&self) -> [usize; 3] {
        let credentials = self.credentials().limit();
        let targets = self.targets();
        [
            credentials,
            targets.stores.limit(),
            targets.changing.limit(),
        ]
    }

    /// The denied directories that are scanned: every location but the system
    /// directories, whose entries describe the running system, not stored secrets.
    fn scanned(&self) -> impl Iterator<Item = &PathBuf> {
        self.stores.iter().chain(&self.changing_dirs)
    }

    /// The recorded credential identities. A panic elsewhere cannot leave the set half
    /// written, so a poisoned lock is still usable.
    fn credentials(&self) -> MutexGuard<'_, Identities> {
        self.credentials
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// What the scans found; usable after a panic elsewhere like the credentials.
    fn targets(&self) -> MutexGuard<'_, Targets> {
        self.targets.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Patterns {
    /// Tells whether the path is denied. See [`DenyList::denies`].
    pub(super) fn denies(&self, path: &Path) -> bool {
        let Some(folded) = fold(path) else {
            return true;
        };
        let (parent, name) = folded.rsplit_once(is_separator).unwrap_or_default();
        denies_name(name)
            || self.in_denied_dir(&folded)
            || (name.starts_with(INDEX_FILE_PREFIX)
                && self.data_dirs.iter().any(|dir| dir == parent))
    }

    /// Tells whether a location met while resolving a path is denied. A directory
    /// passed through, or a link that stands for one, is matched against the denied
    /// directories only: the name rules are for files. A link in the last place is
    /// judged like the file it stands for, by its own name; where it leads is judged
    /// when the resolution gets there.
    pub(super) fn denies_hop(&self, path: &Path, hop: Hop) -> bool {
        match hop {
            Hop::Directory => fold(path).is_none_or(|folded| self.in_denied_dir(&folded)),
            Hop::Link | Hop::End => self.denies(path),
        }
    }

    /// Tells whether a location met while resolving a requested directory is denied:
    /// [`Self::denies_hop`], except that the location the resolution ends at is that
    /// directory and is matched against the denied directories only, like every
    /// directory on the way. A link in the last place is still judged by its own name.
    pub(super) fn denies_hop_to_dir(&self, path: &Path, hop: Hop) -> bool {
        let hop = match hop {
            Hop::End => Hop::Directory,
            Hop::Directory | Hop::Link => hop,
        };
        self.denies_hop(path, hop)
    }

    /// Tells whether a directory lies at or below a denied location, as given or with
    /// the links of its existing part resolved.
    pub(super) fn covers(&self, dir: &Path) -> bool {
        let mut known = HashMap::new();
        [Some(dir.to_path_buf()), resolve_existing(dir, &mut known)]
            .into_iter()
            .flatten()
            .filter_map(|path| fold(&path))
            .any(|folded| self.in_denied_dir(&folded))
    }

    fn in_denied_dir(&self, folded: &str) -> bool {
        self.dirs.iter().any(|dir| is_within(folded, dir))
    }
}

/// Borrows each path of a list.
fn as_paths(paths: &[PathBuf]) -> Vec<&Path> {
    paths.iter().map(PathBuf::as_path).collect()
}

/// Tells whether a folded file name is denied wherever it is.
fn denies_name(name: &str) -> bool {
    SECRET_NAMES.contains(&name)
        || SECRET_NAME_PREFIXES
            .iter()
            .any(|prefix| name.starts_with(prefix))
        || SECRET_NAME_SUFFIXES
            .iter()
            .any(|suffix| name.ends_with(suffix))
        || (name.starts_with(SSH_KEY_PREFIX) && !name.contains('.'))
}

/// Tells whether two paths name the same location under the matching rules of the
/// deny list.
pub(super) fn same_location(left: &Path, right: &Path) -> bool {
    fold(left).is_some_and(|left| Some(left) == fold(right))
}

/// Tells whether a [`DenyContext`] takes `path` as one of its locations: an absolute
/// path, free of `..`, UTF-8, at most 4096 bytes long with no name over 255 bytes, and
/// not the file system root. [`DenyList::new`] refuses a context with any other path,
/// so a caller leaves such a candidate root out of the context.
pub fn fits_deny_context(path: &Path) -> bool {
    checked(path).is_ok()
}

/// Checks the form of a context path. The file system root is refused: every
/// location below it would cover the whole system.
fn checked(path: &Path) -> Result<PathBuf, SafeFsError> {
    let path = normalize(path).map_err(|_| SafeFsError::InvalidContext)?;
    if path.file_name().is_none() {
        return Err(SafeFsError::InvalidContext);
    }
    Ok(path)
}

/// Checks a list of context paths, which must not be empty.
fn checked_all(paths: &[PathBuf]) -> Result<Vec<PathBuf>, SafeFsError> {
    if paths.is_empty() {
        return Err(SafeFsError::InvalidContext);
    }
    paths.iter().map(|path| checked(path)).collect()
}

/// Brings a UTF-8 path to the one form used for matching: decomposed, case folded,
/// then composed again (NFC), with one kind of separator; `None` for any other path.
/// ASCII text is the same in every normalization form, so it is only lower-cased.
///
/// Case folding goes to lower case, upper case and lower case again, so letters with
/// several lower-case forms meet: the long s and `s`, `ß`, `ẞ` and `ss`; a sigma
/// takes the final or the medial form by its place in the word, whichever form it
/// had. This comes close to the full Unicode case folding of case-insensitive file
/// systems without its tables; the dotless `ı` folds further, to `i`, which only
/// makes the list stricter.
pub(super) fn fold(path: &Path) -> Option<String> {
    let text = path.to_str()?;
    let folded = if text.is_ascii() {
        text.to_ascii_lowercase()
    } else {
        let upper = text.nfd().collect::<String>().to_lowercase().to_uppercase();
        let lower = upper.to_lowercase();
        lower.nfc().collect()
    };
    // Windows accepts `/` as well; other systems have one separator only.
    if cfg!(windows) {
        return Some(folded.replace(is_separator, MAIN_SEPARATOR_STR));
    }
    Some(folded)
}

/// Tells whether a folded path is a folded directory or lies below it.
fn is_within(path: &str, dir: &str) -> bool {
    path.strip_prefix(dir).is_some_and(|rest| {
        rest.is_empty() || rest.starts_with(is_separator) || dir.ends_with(is_separator)
    })
}

/// Folds each location as given and with the links of its longest existing part
/// resolved; the part that does not exist yet is appended as written.
fn with_resolved<'a>(
    paths: impl IntoIterator<Item = &'a Path>,
    known: &mut HashMap<PathBuf, Resolved>,
) -> Vec<String> {
    let mut folded: Vec<String> = paths
        .into_iter()
        .flat_map(|path| [Some(path.to_path_buf()), resolve_existing(path, known)])
        .flatten()
        .filter_map(|path| fold(&path))
        .collect();
    folded.sort_unstable();
    folded.dedup();
    folded
}

/// A prefix of a location with its links resolved.
#[derive(Clone)]
struct Resolved {
    path: PathBuf,
    exists: bool,
}

/// Resolves the links of the longest existing part of an absolute path, one
/// component at a time; `known` keeps the prefixes resolved so far, so locations that
/// share a parent cost one lookup for it, and nothing below a missing prefix is
/// looked up.
fn resolve_existing(path: &Path, known: &mut HashMap<PathBuf, Resolved>) -> Option<PathBuf> {
    resolve_prefix(path, known).map(|resolved| resolved.path)
}

fn resolve_prefix(path: &Path, known: &mut HashMap<PathBuf, Resolved>) -> Option<Resolved> {
    if let Some(resolved) = known.get(path) {
        return Some(resolved.clone());
    }
    let resolved = match (path.parent(), path.file_name()) {
        (Some(parent), Some(name)) => {
            let parent = resolve_prefix(parent, known)?;
            resolve_child(parent.path.join(name), parent.exists)
        }
        _ => Resolved {
            path: fs::canonicalize(path).ok()?,
            exists: true,
        },
    };
    known.insert(path.to_path_buf(), resolved.clone());
    Some(resolved)
}

/// Resolves one component below an already resolved parent.
fn resolve_child(joined: PathBuf, parent_exists: bool) -> Resolved {
    if !parent_exists {
        return Resolved {
            path: joined,
            exists: false,
        };
    }
    match fs::symlink_metadata(&joined) {
        Ok(meta) if meta.file_type().is_symlink() => match fs::canonicalize(&joined) {
            Ok(path) => Resolved { path, exists: true },
            Err(_) => Resolved {
                path: joined,
                exists: false,
            },
        },
        Ok(_) => Resolved {
            path: joined,
            exists: true,
        },
        Err(_) => Resolved {
            path: joined,
            exists: false,
        },
    }
}

#[cfg(all(test, unix))]
mod tests {
    use std::fs;
    use std::ops::Range;
    use std::os::unix::fs::symlink;
    use std::path::{Path, PathBuf};
    use std::time::{Instant, SystemTime};

    use tempfile::TempDir;

    use super::super::identity::{ENTRY_BYTES, Identities};
    use super::super::sys::FileId;
    use super::{
        CONFIG_SECRET_DIRS, DenyContext, DenyList, HOME_BROWSER_PROFILES, HOME_KEY_STORES,
        HOME_TOKEN_STORES, MAX_SCAN_ENTRIES, SECRET_NAME_PREFIXES, SECRET_NAME_SUFFIXES,
        SECRET_NAMES, SSH_KEY_PREFIX, SYSTEM_DIRS, SafeFsError, fold,
    };
    use crate::safefs::MAX_PATH_BYTES;
    use crate::safefs::tests::temp_dir;

    /// A home directory with a Claude configuration root and a data directory.
    struct Home {
        _dir: TempDir,
        home: PathBuf,
    }

    impl Home {
        fn new() -> Self {
            let dir = temp_dir();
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
            data.join("cache").join("index.db"),
            home.join(".sshx").join("notes"),
            home.join("monkey"),
        ];
        assert_all(&deny, &allowed, false);
    }

    #[test]
    fn covers_credential_history_and_browser_locations() {
        let fixture = Home::new();
        let deny = fixture.deny();
        let (home, root) = (&fixture.home, fixture.root());
        let at_home = [
            ".password-store/mail.gpg",
            ".local/share/keyrings/login.keyring",
            ".local/share/kwalletd/kdewallet.kwl",
            "Library/Keychains/login.keychain-db",
            ".azure/msal_token_cache.json",
            ".config/gcloud/credentials.db",
            ".kube/config",
            ".docker/config.json",
            ".config/gh/hosts.yml",
            ".config/git/credentials",
            ".mozilla/firefox/p/logins.json",
            ".librewolf/p/cookies.sqlite",
            ".config/google-chrome/Default/Cookies",
            ".config/google-chrome-beta/Default/Cookies",
            ".config/google-chrome-unstable/Default/Cookies",
            ".config/chromium/Default/Login Data",
            ".config/BraveSoftware/Brave-Browser/Default/Cookies",
            ".config/microsoft-edge/Default/Cookies",
            ".config/vivaldi/Default/Cookies",
            ".config/opera/Cookies",
            ".local/share/epiphany/cookies.sqlite",
            ".var/app/org.mozilla.firefox/.mozilla/p/logins.json",
            ".var/app/com.google.Chrome/config/google-chrome/Default/Cookies",
            ".var/app/org.chromium.Chromium/config/chromium/Default/Cookies",
            ".var/app/com.brave.Browser/config/BraveSoftware/Default/Cookies",
            ".var/app/com.microsoft.Edge/config/microsoft-edge/Default/Cookies",
            "snap/firefox/common/.mozilla/p/logins.json",
            "snap/chromium/common/chromium/Default/Cookies",
            "Library/Application Support/Google/Chrome/Default/Cookies",
            "Library/Application Support/Chromium/Default/Cookies",
            "Library/Application Support/BraveSoftware/Default/Cookies",
            "Library/Application Support/Microsoft Edge/Default/Cookies",
            "Library/Application Support/Firefox/Profiles/p/logins.json",
            "Library/Safari/History.db",
            "Library/Cookies/Cookies.binarycookies",
            "AppData/Local/Google/Chrome/User Data/Default/Cookies",
            "AppData/Local/Microsoft/Edge/User Data/Default/Cookies",
            "AppData/Local/BraveSoftware/Brave-Browser/User Data/Default/Cookies",
            "AppData/Roaming/Mozilla/Firefox/Profiles/p/logins.json",
        ];
        let anywhere = [
            ".netrc",
            "_netrc",
            ".git-credentials",
            ".npmrc",
            ".pypirc",
            ".bash_history",
            ".zsh_history",
            ".zhistory",
            ".sh_history",
            ".histfile",
            "fish_history",
            ".python_history",
            ".node_repl_history",
            ".psql_history",
            ".mysql_history",
            ".sqlite_history",
            "history.jsonl",
            ".credentials.json.bak",
            ".credentials.json~",
            ".credentials.json.old",
            ".credentials.json.tmp",
            ".credentials.json (deleted)",
            ".claude.json.corrupted.1700000000",
            "server.pem",
            "client.p12",
            "client.pfx",
            "id_rsa",
            "id_ed25519_work",
        ];
        let mut denied: Vec<PathBuf> = at_home.iter().map(|rest| home.join(rest)).collect();
        for name in anywhere {
            denied.push(home.join("work").join(name));
            denied.push(root.join(name));
        }
        assert_all(&deny, &denied, true);
        // Read by the application: the Claude state file and its backups, public keys,
        // transcripts, and look-alike names.
        let allowed = [
            home.join(".claude.json"),
            root.join("backups").join(".claude.json.backup.1700000000"),
            home.join(".ssh-notes").join("id_rsa.pub"),
            home.join("work").join("id_rsa.pub"),
            root.join("projects").join("p").join("history.jsonl.md"),
            home.join(".config").join("claude").join("settings.json"),
            home.join(".config").join("ghostty").join("config"),
            home.join(".dockerfile"),
            home.join("snap").join("code").join("x"),
        ];
        assert_all(&deny, &allowed, false);
    }

    #[test]
    fn name_rules_are_written_in_the_matching_form() {
        let names = SECRET_NAMES
            .iter()
            .chain(SECRET_NAME_PREFIXES)
            .chain(SECRET_NAME_SUFFIXES)
            .chain([&SSH_KEY_PREFIX]);
        for name in names {
            assert_eq!(fold(Path::new(name)).as_deref(), Some(*name));
        }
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
            // The long s folds to `s`, `ß` to `ss`.
            home.join(".\u{17f}sh").join("config"),
            home.join(".\u{17f}\u{17f}h").join("config"),
            home.join(".pa\u{df}word-store").join("mail.gpg"),
            home.join(".pa\u{1e9e}word-store").join("mail.gpg"),
            home.join(".SSH").join("id_rsa"),
            fixture.root().join("State").join("run.json"),
            fixture.data().join("INDEX.DB"),
        ];
        assert_all(&deny, &spellings, true);
    }

    #[test]
    fn folds_the_final_and_the_medial_sigma_alike() {
        let fixture = Home::new();
        let base = fixture.home.parent().expect("parent");
        // A home in capitals; lower-casing turns its last sigma into a final one.
        let capitals = base.join("\u{39f}\u{394}\u{3a5}\u{3a3}\u{3a3}\u{395}\u{391}\u{3a3}");
        let context = DenyContext {
            home: capitals.clone(),
            claude_config_dirs: vec![capitals.join(".claude")],
            ..fixture.context()
        };
        let deny = build(&context);
        for last in ['\u{3c2}', '\u{3c3}'] {
            let home = base.join(format!(
                "\u{3bf}\u{3b4}\u{3c5}\u{3c3}\u{3c3}\u{3b5}\u{3b1}{last}"
            ));
            assert!(deny.denies(&home.join(".ssh").join("config")), "{last}");
        }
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
    fn judges_a_path_with_its_dot_components_and_repeated_separators_dropped() {
        let fixture = Home::new();
        let deny = fixture.deny();
        let home = fixture.home.to_str().expect("UTF-8 path");
        let denied = [
            format!("{home}/./.ssh/config"),
            format!("{home}//.aws/credentials"),
            format!("{home}/.ssh/./id_rsa.pub"),
            format!("{home}/data/./index.db"),
        ];
        assert_all(&deny, &denied.map(PathBuf::from), true);
        let allowed = format!("{home}/.claude/projects/./p//a.jsonl");
        assert_all(&deny, &[PathBuf::from(allowed)], false);
    }

    #[test]
    fn denies_a_path_the_gate_would_refuse_for_its_form() {
        let fixture = Home::new();
        let deny = fixture.deny();
        let transcript = fixture.root().join("projects").join("p").join("a.jsonl");
        assert!(!deny.denies(&transcript));
        let back_in = fixture
            .root()
            .join("projects")
            .join("..")
            .join("projects")
            .join("p")
            .join("a.jsonl");
        let deep = fixture.root().join("d/".repeat(MAX_PATH_BYTES / 2));
        let refused = [
            fixture
                .home
                .join("work")
                .join("..")
                .join(".ssh")
                .join("config"),
            back_in,
            PathBuf::from("a.jsonl"),
            PathBuf::from(".ssh").join("config"),
            deep,
        ];
        assert_all(&deny, &refused, true);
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
    fn resolves_the_locations_again_for_every_question() {
        let fixture = Home::new();
        let deny = fixture.deny();
        let store = fixture.home.join("dotfiles").join("kube");
        fs::create_dir_all(&store).expect("directory");
        let config = store.join("config");
        assert!(!deny.denies(&config));
        symlink(&store, fixture.home.join(".kube")).expect("symbolic link");
        assert!(deny.denies(&config));
    }

    #[test]
    fn a_location_linked_to_the_system_root_denies_everything() {
        let fixture = Home::new();
        let deny = fixture.deny();
        symlink("/", fixture.home.join(".docker")).expect("symbolic link");
        let transcript = fixture.root().join("projects").join("p").join("a.jsonl");
        assert!(deny.denies(&transcript));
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
            DenyContext {
                home: PathBuf::from("/"),
                ..fixture.context()
            },
            DenyContext {
                home: PathBuf::from("/."),
                ..fixture.context()
            },
            DenyContext {
                anthropic_config_dir: Some(PathBuf::from("/")),
                ..fixture.context()
            },
            DenyContext {
                data_dirs: vec![PathBuf::from("/")],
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

    #[test]
    fn a_path_fits_the_context_exactly_when_the_list_takes_it() {
        use std::ffi::OsStr;
        use std::os::unix::ffi::OsStrExt;

        let fixture = Home::new();
        let long_name = "n".repeat(256);
        let longest_name = "n".repeat(255);
        let deep = fixture.home.join("d/".repeat(MAX_PATH_BYTES / 2));
        let paths = [
            (fixture.root(), true),
            (fixture.home.join(&longest_name), true),
            (fixture.home.join(".").join("x"), true),
            (PathBuf::new(), false),
            (PathBuf::from("relative"), false),
            (PathBuf::from("a/../b"), false),
            (fixture.home.join("..").join("b"), false),
            (PathBuf::from("/"), false),
            (PathBuf::from("/."), false),
            (fixture.home.join(long_name), false),
            (deep, false),
            (
                Path::new(OsStr::from_bytes(b"/h/\xff")).to_path_buf(),
                false,
            ),
        ];
        for (path, fits) in paths {
            assert_eq!(super::fits_deny_context(&path), fits, "{path:?}");
            let context = DenyContext {
                claude_config_dirs: vec![path.clone()],
                ..fixture.context()
            };
            assert_eq!(DenyList::new(&context).is_ok(), fits, "{path:?}");
        }
    }

    #[test]
    fn keeps_room_for_what_the_scans_can_find() {
        // One identity per token refresh, and sixteen full scans of every secret store.
        const CREDENTIAL_REPLACEMENTS: usize = 4096;
        const STORE_SCANS: usize = 16;
        let fixture = Home::new();
        let mut deny = fixture.deny();
        let stores = HOME_KEY_STORES.len() + HOME_TOKEN_STORES.len() + 1;
        let changing = HOME_BROWSER_PROFILES.len() + CONFIG_SECRET_DIRS.len();
        let expected = [
            CREDENTIAL_REPLACEMENTS,
            stores * MAX_SCAN_ENTRIES * STORE_SCANS,
            changing * MAX_SCAN_ENTRIES,
        ];
        assert_eq!(deny.identity_limits(), expected);
        // Each new configuration root brings secret directories to scan.
        deny.add_config_dirs(&[fixture.home.join(".config").join("claude")]);
        let [_, _, changing_limit] = deny.identity_limits();
        let more = CONFIG_SECRET_DIRS.len() * MAX_SCAN_ENTRIES;
        assert_eq!(changing_limit, expected[2] + more);
    }

    /// Slots of the hash table that the bound of the store set fills exactly: a table
    /// has a power of two of them and holds seven eighths as many identities.
    const STORE_TABLE_SLOTS: usize = 1 << 17;
    /// Identities a table of so many slots holds before it grows.
    const STORE_TABLE_CAPACITY: usize = STORE_TABLE_SLOTS / 8 * 7;
    /// Most bytes one identity takes, besides its control byte, on 64-bit Linux.
    const MAX_ENTRY_BYTES: usize = 56;
    /// Bytes of a slot: an identity and its control byte. The few control bytes past
    /// the last slot are left out.
    const SLOT_BYTES: usize = MAX_ENTRY_BYTES + 1;
    /// What the documentation of the bounds gives for the table of the store set after
    /// it doubled once.
    const STORE_TABLE_BYTES_GROWN_ONCE: usize = 15_000_000;
    /// What the documentation of the bounds gives for the table of the store set at
    /// most, after it doubled twice.
    const STORE_TABLE_BYTES_GROWN_TWICE: usize = 30_000_000;
    /// Observations, each bringing as many new files to every store as a scan reaches.
    /// The grown table has room for fifteen of them beyond the bound, and the marks of
    /// removed entries take at most one observation's worth of it per observation, so
    /// four cannot make the table grow again, whatever the hashes.
    const STORE_CHURN_ROUNDS: u64 = 4;

    #[test]
    fn the_store_set_doubles_its_table_on_the_first_observation_past_its_bound() {
        let fixture = Home::new();
        let [_, limit, _] = fixture.deny().identity_limits();
        assert_eq!(limit, STORE_TABLE_CAPACITY);
        let stores = HOME_KEY_STORES.len() + HOME_TOKEN_STORES.len() + 1;
        let per_observation = u64::try_from(stores * MAX_SCAN_ENTRIES).expect("small");
        let filled = u64::try_from(limit).expect("small");
        let born = Some(SystemTime::UNIX_EPOCH);
        let ids = |inodes: Range<u64>| inodes.map(move |inode| FileId::made_up(0, inode, born));
        let mut set = Identities::new(limit);
        let now = Instant::now();
        set.record(ids(0..filled), now);
        assert_eq!(set.capacity(), STORE_TABLE_CAPACITY);
        for round in 0..STORE_CHURN_ROUNDS {
            let first = filled + round * per_observation;
            set.record(ids(first..first + per_observation), now);
            assert_eq!(set.len(), limit);
            let capacity = set.capacity();
            assert!(capacity > STORE_TABLE_CAPACITY, "{capacity}");
            assert!(capacity <= 2 * STORE_TABLE_CAPACITY, "{capacity}");
        }
        // The sizes the documentation gives, checked when the tests are built.
        const { assert!(ENTRY_BYTES <= MAX_ENTRY_BYTES) };
        const { assert!(2 * STORE_TABLE_SLOTS * SLOT_BYTES <= STORE_TABLE_BYTES_GROWN_ONCE) };
        const { assert!(4 * STORE_TABLE_SLOTS * SLOT_BYTES <= STORE_TABLE_BYTES_GROWN_TWICE) };
    }

    #[test]
    fn scans_no_system_directory() {
        let fixture = Home::new();
        let deny = fixture.deny();
        for location in deny.scanned() {
            let system = SYSTEM_DIRS.iter().any(|dir| location.starts_with(dir));
            assert!(!system, "{location:?}");
        }
        assert!(deny.denies(Path::new("/proc/self/environ")));
    }
}
