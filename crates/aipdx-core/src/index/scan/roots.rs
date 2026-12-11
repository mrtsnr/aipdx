//! Candidate configuration roots, and their resolution to the directories they reach.

use std::ffi::OsStr;
use std::fmt;
use std::path::{Path, PathBuf};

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
