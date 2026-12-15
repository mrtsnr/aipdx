//! The transcript roots of a pass and the file gate they are read through, built from
//! the home directory and the configuration directories that the caller reads from the
//! environment; nothing here reads an environment variable.

use std::ffi::OsString;
use std::fmt;
use std::path::{Path, PathBuf};

use crate::index::scan::{
    AcceptedRoot, RootCandidate, RootReport, RootState, default_candidates, resolve_roots,
};
use crate::safefs::{DenyContext, DenyList, SafeFs, SafeFsError, fits_deny_context};

#[cfg(test)]
mod tests;

/// Where the configuration roots and the secret stores of the user are, as the caller
/// found them.
pub struct HomeDirs {
    /// The home directory of the user.
    pub home: PathBuf,
    /// The configuration directory variable (`CLAUDE_CONFIG_DIR`); empty counts as
    /// unset.
    pub claude_config_dir: Option<OsString>,
    /// The directory of the identity profiles (`ANTHROPIC_CONFIG_DIR`); empty counts
    /// as unset, which means its default below the home directory.
    pub anthropic_config_dir: Option<PathBuf>,
}

/// The roots that one pass reads and the gate that opens their transcripts.
pub struct PassGate {
    /// The gate, built from the real paths of [`Self::roots`].
    pub gate: SafeFs,
    /// The roots accepted, in the order of the candidates.
    pub roots: Vec<AcceptedRoot>,
    /// Every other candidate with what became of it, in the order of the candidates:
    /// missing, a duplicate, refused by the deny list, not a path of a root or not
    /// reachable.
    pub not_accepted: Vec<RootReport>,
}

/// Why the gate of a pass could not be built. Holds no path.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GateError {
    /// The home directory, the directory of the identity profiles or the data
    /// directory is not a path that the deny list takes (see [`fits_deny_context`]):
    /// a list without it would miss locations, so no root is read.
    Context,
    /// The gate refused the accepted roots.
    Gate(SafeFsError),
}

impl fmt::Display for GateError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Context => f.write_str("the locations to keep from reading are not valid"),
            Self::Gate(error) => write!(f, "the transcript roots were refused: {error}"),
        }
    }
}

impl std::error::Error for GateError {}

impl PassGate {
    /// Whether the gate accepted no root while at least one candidate could not be
    /// taken: refused by the deny list, not a usable path of a root, such as a relative
    /// one, or not reachable. A missing candidate does not count.
    pub fn refused_only(&self) -> bool {
        self.roots.is_empty()
            && self
                .not_accepted
                .iter()
                .any(|report| is_refused(&report.state))
    }
}

impl fmt::Debug for PassGate {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PassGate")
            .field("roots", &self.roots.len())
            .field("not_accepted", &self.not_accepted.len())
            .finish_non_exhaustive()
    }
}

/// The gate of a pass over the default roots of `dirs`: the root in the home
/// directory, the configuration directory when set, and the root of older versions
/// (see [`default_candidates`]). `data_dir` is the data directory of the index, as
/// resolved ([`crate::index::db::IndexDb::data_dir`]), whose index files the gate
/// refuses.
///
/// # Errors
/// See [`pass_gate`].
pub fn default_pass_gate(dirs: &HomeDirs, data_dir: &Path) -> Result<PassGate, GateError> {
    pass_gate(&candidates_of(dirs), dirs, data_dir)
}

/// The gate of a pass over `candidates`, in their order. The deny list names as
/// configuration roots every candidate and every default root of `dirs` whose path it
/// takes ([`fits_deny_context`]); a candidate it does not take is reported
/// [`RootState::Invalid`] and read from nowhere. Finding no root is no error: the gate
/// is built for none and the pass reads nothing.
///
/// # Errors
/// [`GateError::Context`] when the home directory, the directory of the identity
/// profiles or `data_dir` does not fit the deny list; [`GateError::Gate`] when the
/// gate refuses an accepted root.
pub fn pass_gate(
    candidates: &[RootCandidate],
    dirs: &HomeDirs,
    data_dir: &Path,
) -> Result<PassGate, GateError> {
    let claude_config_dirs = candidates
        .iter()
        .chain(&candidates_of(dirs))
        .map(|candidate| candidate.path.clone())
        .filter(|path| fits_deny_context(path))
        .collect();
    let context = DenyContext {
        home: dirs.home.clone(),
        claude_config_dirs,
        anthropic_config_dir: dirs.anthropic_config_dir.clone(),
        data_dirs: vec![data_dir.to_path_buf()],
    };
    let deny = DenyList::new(&context).map_err(|_| GateError::Context)?;
    let (roots, not_accepted) = accepted(resolve_roots(candidates, &deny));
    let real_paths: Vec<PathBuf> = roots
        .iter()
        .map(|root| root.real_path().to_path_buf())
        .collect();
    let gate = SafeFs::new(&real_paths, deny).map_err(GateError::Gate)?;
    Ok(PassGate {
        gate,
        roots,
        not_accepted,
    })
}

/// The default candidate roots of `dirs`.
fn candidates_of(dirs: &HomeDirs) -> Vec<RootCandidate> {
    default_candidates(&dirs.home, dirs.claude_config_dir.as_deref())
}

/// Splits the reports into the roots accepted and the other reports, both in order.
fn accepted(reports: Vec<RootReport>) -> (Vec<AcceptedRoot>, Vec<RootReport>) {
    let mut roots = Vec::new();
    let mut others = Vec::new();
    for report in reports {
        match report.state {
            RootState::Accepted(root) => roots.push(root),
            state => others.push(RootReport {
                origin: report.origin,
                state,
            }),
        }
    }
    (roots, others)
}

/// Whether a candidate in `state` could not be taken: refused by the deny list, not a
/// usable path of a root, or not reachable. A duplicate follows an accepted root, which
/// is read, and a missing candidate does not count.
// No wildcard arm: a new state fails to compile here until it is sorted.
#[deny(
    clippy::wildcard_enum_match_arm,
    clippy::match_wildcard_for_single_variants
)]
const fn is_refused(state: &RootState) -> bool {
    match state {
        RootState::Denied | RootState::Invalid(_) | RootState::Unavailable(_) => true,
        RootState::Accepted(_) | RootState::Duplicate { .. } | RootState::Missing => false,
    }
}
