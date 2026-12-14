//! Candidate configuration roots, and their resolution to the directories they reach.

use std::ffi::OsStr;
use std::fmt;
use std::path::{Path, PathBuf};

use crate::safefs::{
    DenyList, DirState, FileKey, ResolvedRoot, SafeFsError, refuses_root, resolve_root,
};

#[cfg(test)]
mod tests;

/// The default configuration root, below the home directory.
const DEFAULT_ROOT: &str = ".claude";
/// The configuration root that older versions used, below the home directory.
const LEGACY_ROOT: [&str; 2] = [".config", "claude"];

/// Where a configuration root comes from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RootOrigin {
    /// The default root in the home directory.
    Default,
    /// The configuration directory variable.
    Env,
    /// The root that older versions used in the home directory.
    XdgLegacy,
}

/// A path that may hold a configuration root, not resolved yet.
#[derive(Clone)]
pub struct RootCandidate {
    /// The path as given.
    pub path: PathBuf,
    /// Where the path comes from.
    pub origin: RootOrigin,
}

impl fmt::Debug for RootCandidate {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RootCandidate")
            .field("origin", &self.origin)
            .finish_non_exhaustive()
    }
}

/// The default roots in order: the root in the home directory, the configuration
/// directory when it is set and not empty, and the root of older versions in the home
/// directory. The caller reads the home and configuration directories from the
/// environment; nothing here does. No path is checked yet: resolving the roots does.
///
/// Build the deny list context from the same home and configuration directories, with
/// every candidate among its configuration roots whose path the context takes (see
/// [`crate::safefs::DenyContext`]). [`crate::safefs::DenyList::new`] refuses a context
/// with any other path, and [`resolve_roots`] reports such a candidate
/// [`RootState::Invalid`], so leave it out. Only with the others in does
/// [`resolve_roots`] refuse a root where the gate does (see there).
///
/// The other paths of the context, such as the home directory, must meet the same
/// conditions, at least one data directory must be given, and at least one candidate
/// must be left: a home directory that is the file system root, or a context with no
/// configuration root left or no data directory, is refused whatever the candidates,
/// and then no root can be read.
pub fn default_candidates(home: &Path, config_dir: Option<&OsStr>) -> Vec<RootCandidate> {
    let mut candidates = vec![RootCandidate {
        path: home.join(DEFAULT_ROOT),
        origin: RootOrigin::Default,
    }];
    if let Some(dir) = config_dir.filter(|dir| !dir.is_empty()) {
        candidates.push(RootCandidate {
            path: PathBuf::from(dir),
            origin: RootOrigin::Env,
        });
    }
    candidates.push(RootCandidate {
        path: home.join(LEGACY_ROOT.iter().collect::<PathBuf>()),
        origin: RootOrigin::XdgLegacy,
    });
    candidates
}

/// What became of a candidate root.
#[derive(Debug)]
pub enum RootState {
    /// The root is read.
    Accepted(AcceptedRoot),
    /// An earlier candidate, at this index, reached the same root directory or the
    /// same transcript directory: the transcripts would be read twice.
    Duplicate {
        /// Index of the earlier candidate.
        of: usize,
    },
    /// Nothing carries the name, or a link there leads nowhere.
    Missing,
    /// The gate refuses the root: a denied location covers the root or its transcript
    /// directory, or the way to the transcript directory passes a denied location or a
    /// link named like a denied file. Like the gate, it does not judge the root or the
    /// transcript directory by the name rules for files.
    Denied,
    /// The path is not one of a root: relative, with `..`, not UTF-8, too long, the
    /// file system root, or not a directory.
    Invalid(SafeFsError),
    /// The root cannot be reached: no permission, a cycle of links, or a platform
    /// that reports no file identities.
    Unavailable(SafeFsError),
}

/// A candidate root and what became of it.
#[derive(Debug)]
pub struct RootReport {
    /// Where the candidate comes from.
    pub origin: RootOrigin,
    /// What became of it.
    pub state: RootState,
}

/// A root to read transcripts from, resolved to the directory it reaches, for the pass
/// it was resolved for.
#[derive(Debug)]
pub struct AcceptedRoot {
    /// Boxed, so that the state of a candidate stays small whatever became of it.
    root: Box<ResolvedRoot>,
    origin: RootOrigin,
}

impl AcceptedRoot {
    /// The real path of the root, links resolved: the gate is built from it.
    pub fn real_path(&self) -> &Path {
        &self.root.real_path
    }

    /// Where the root comes from.
    pub const fn origin(&self) -> RootOrigin {
        self.origin
    }

    /// The given path of the root ends in a symbolic link.
    pub const fn is_link(&self) -> bool {
        self.root.is_link
    }

    /// Identity of the transcript directory when the root was accepted, if it had one.
    pub(super) fn transcript_dir_key(&self) -> Option<FileKey> {
        RootKeys::of(&self.root).transcript_dir
    }

    /// Nothing carried the name of the transcript directory when the root was
    /// accepted: not a directory, and not a link whose target is missing.
    pub(super) const fn transcript_dir_missing(&self) -> bool {
        matches!(self.root.transcript_dir, DirState::Missing)
    }
}

/// Resolves the candidates in order and refuses a later one that reaches the root
/// directory or the transcript directory of an earlier accepted one (same identity).
/// The reports come in the order of the candidates. A refused candidate leaves the
/// others as they are.
///
/// The reports hold for one pass over the roots: resolve the candidates again before
/// every pass, and build the gate from the roots accepted then. A root or transcript
/// directory created, removed or replaced since the last resolution is seen only by
/// the next one.
///
/// A candidate is refused where the gate would refuse it on one condition: `deny`
/// comes from a context that names every candidate among its configuration roots
/// ([`crate::safefs::DenyContext::claude_config_dirs`]) but those reported
/// [`RootState::Invalid`] for the form of their path, as when both are built from the
/// same home and configuration directories (see [`default_candidates`]). Then the
/// gate can be built from the accepted roots with that deny list. The gate adds the
/// roots it is built from to the configuration roots of its deny list and denies their
/// secret directories (such as `state`), which this resolution does not: if the context
/// leaves out a root that is accepted, a root whose transcript directory leads into a
/// secret directory of that root, its own included, is accepted too, and the gate built
/// from the accepted roots then refuses every root, so nothing is read.
pub fn resolve_roots(candidates: &[RootCandidate], deny: &DenyList) -> Vec<RootReport> {
    let resolved: Vec<Result<ResolvedRoot, RootState>> = candidates
        .iter()
        .map(|candidate| resolve_candidate(&candidate.path, deny))
        .collect();
    let keys: Vec<Option<RootKeys>> = resolved
        .iter()
        .map(|root| root.as_ref().ok().map(RootKeys::of))
        .collect();
    let duplicates = mark_duplicates(&keys);
    candidates
        .iter()
        .zip(resolved)
        .zip(duplicates)
        .map(|((candidate, resolved), duplicate)| {
            let state = match (resolved, duplicate) {
                (Err(state), _) => state,
                (Ok(_), Some(of)) => RootState::Duplicate { of },
                (Ok(root), None) => RootState::Accepted(AcceptedRoot {
                    root: Box::new(root),
                    origin: candidate.origin,
                }),
            };
            RootReport {
                origin: candidate.origin,
                state,
            }
        })
        .collect()
}

/// Identities of a resolved root and of its transcript directory, when present.
#[derive(Clone, Copy, PartialEq, Eq)]
struct RootKeys {
    root: FileKey,
    transcript_dir: Option<FileKey>,
}

impl RootKeys {
    const fn of(root: &ResolvedRoot) -> Self {
        let transcript_dir = match root.transcript_dir {
            DirState::Present { key, .. } => Some(key),
            DirState::Missing | DirState::Unavailable(_) => None,
        };
        Self {
            root: root.key,
            transcript_dir,
        }
    }

    /// Tells whether two roots reach the same root directory or the same transcript
    /// directory.
    fn same_place(&self, other: &Self) -> bool {
        self.root == other.root
            || (self.transcript_dir.is_some() && self.transcript_dir == other.transcript_dir)
    }
}

/// For each resolved root, the index of the first earlier root, itself no duplicate,
/// with the same root identity or the same transcript directory identity.
fn mark_duplicates(keys: &[Option<RootKeys>]) -> Vec<Option<usize>> {
    let mut marks: Vec<Option<usize>> = Vec::with_capacity(keys.len());
    for (index, key) in keys.iter().enumerate() {
        let first = key.and_then(|key| {
            (0..index).find(|&earlier| {
                marks[earlier].is_none()
                    && keys[earlier].is_some_and(|other| key.same_place(&other))
            })
        });
        marks.push(first);
    }
    marks
}

/// Resolves one candidate and refuses it where the gate would, given a deny list that
/// names every candidate (see [`resolve_roots`]): where a gate built from its real path
/// would be refused, or would refuse to list its transcript directory for a denied
/// location on the way.
fn resolve_candidate(path: &Path, deny: &DenyList) -> Result<ResolvedRoot, RootState> {
    // A path without a last name, such as the file system root, is no root: the deny
    // list context refuses it, as every location lies below the file system root.
    if path.file_name().is_none() {
        return Err(RootState::Invalid(SafeFsError::InvalidPath));
    }
    let root = resolve_root(path).map_err(refused)?;
    if refuses_root(deny, &root.real_path) {
        return Err(RootState::Denied);
    }
    Ok(root)
}

/// The state of a candidate that could not be resolved.
const fn refused(error: SafeFsError) -> RootState {
    match error {
        SafeFsError::NotFound => RootState::Missing,
        SafeFsError::InvalidPath
        | SafeFsError::NonUtf8Path
        | SafeFsError::PathTooLong
        | SafeFsError::Io(std::io::ErrorKind::NotADirectory) => RootState::Invalid(error),
        _ => RootState::Unavailable(error),
    }
}
