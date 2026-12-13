//! A synthetic home directory with configuration roots in a temporary directory, shared
//! by the tests of the roots and of the discovery.

use std::env;
use std::fs;
use std::path::{Component, Path, PathBuf};

use tempfile::TempDir;

use super::{RootReport, RootState, default_candidates, resolve_roots};
use crate::safefs::{DenyContext, DenyList, SafeFsError};

/// Locations the deny list always covers; a temporary directory there is no use.
const SYSTEM_DIRS: &[&str] = &["/proc", "/sys", "/dev"];
/// Where temporary directories go when the one of the environment is no use.
const FALLBACK_TEMP_DIR: &str = "/tmp";
/// Longest path the gate accepts, in bytes.
pub(super) const MAX_PATH: usize = 4096;
/// Longest name in a path the gate accepts, in bytes.
pub(super) const MAX_NAME: usize = 255;
pub(super) const CONTENT: &[u8] = b"{\"type\":\"user\"}\n";
pub(super) const PROJECT: &str = "-home-user-app";
pub(super) const SESSION: &str = "0a1b2c3d-4e5f-6789-abcd-ef0123456789.jsonl";

/// What became of a candidate, comparable.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Seen {
    Accepted { is_link: bool },
    Duplicate(usize),
    Missing,
    Denied,
    Invalid(SafeFsError),
    Unavailable(SafeFsError),
}

/// A home directory and a data directory in a temporary directory.
pub(super) struct Home {
    _dir: TempDir,
    pub(super) home: PathBuf,
    data: PathBuf,
    pub(super) anthropic_config_dir: Option<PathBuf>,
}

impl Home {
    pub(super) fn new() -> Self {
        let dir = temp_dir();
        let home = dir.path().canonicalize().expect("canonical").join("home");
        let data = dir.path().canonicalize().expect("canonical").join("data");
        for path in [&home, &data, &home.join(".ssh")] {
            fs::create_dir_all(path).expect("directory");
        }
        Self {
            _dir: dir,
            home,
            data,
            anthropic_config_dir: None,
        }
    }

    pub(super) fn default_root(&self) -> PathBuf {
        self.home.join(".claude")
    }

    pub(super) fn legacy_root(&self) -> PathBuf {
        self.home.join(".config").join("claude")
    }

    /// The deny list of the home directory, built from the same directories as the
    /// candidates: every candidate whose path the context takes among its configuration
    /// roots, as the candidates are documented to need.
    pub(super) fn deny(&self, config_dir: Option<&Path>) -> DenyList {
        let claude_config_dirs = default_candidates(&self.home, config_dir.map(Path::as_os_str))
            .into_iter()
            .map(|candidate| candidate.path)
            .filter(|path| fits_context(path))
            .collect();
        DenyList::new(&self.context(claude_config_dirs)).expect("valid context")
    }

    /// The deny list context of the home directory with the given configuration roots.
    pub(super) fn context(&self, claude_config_dirs: Vec<PathBuf>) -> DenyContext {
        DenyContext {
            home: self.home.clone(),
            claude_config_dirs,
            anthropic_config_dir: self.anthropic_config_dir.clone(),
            data_dirs: vec![self.data.clone()],
        }
    }

    pub(super) fn resolve(&self, config_dir: Option<&Path>) -> Vec<RootReport> {
        let candidates = default_candidates(&self.home, config_dir.map(Path::as_os_str));
        resolve_roots(&candidates, &self.deny(config_dir))
    }
}

/// Tells whether the deny list context takes a path: absolute, without `..`, UTF-8,
/// within the length limits, and not the file system root.
fn fits_context(path: &Path) -> bool {
    path.to_str().is_some_and(|text| text.len() <= MAX_PATH)
        && path.is_absolute()
        && path.file_name().is_some()
        && path.components().all(|part| match part {
            Component::ParentDir => false,
            Component::Normal(name) => name.len() <= MAX_NAME,
            _ => true,
        })
}

/// A temporary directory that no location of the deny list covers.
fn temp_dir() -> TempDir {
    let base = [env::temp_dir(), PathBuf::from(FALLBACK_TEMP_DIR)]
        .into_iter()
        .find(|dir| {
            dir.canonicalize()
                .is_ok_and(|real| !SYSTEM_DIRS.iter().any(|system| real.starts_with(system)))
        })
        .expect("a temporary directory outside the system directories");
    tempfile::tempdir_in(base).expect("temporary directory")
}

pub(super) fn write(path: &Path, content: &[u8]) {
    fs::create_dir_all(path.parent().expect("a parent")).expect("directories");
    fs::write(path, content).expect("fixture file");
}

/// Makes a root holding one project with one session.
pub(super) fn make_root(root: &Path) {
    write(&root.join("projects").join(PROJECT).join(SESSION), CONTENT);
}

pub(super) fn seen(reports: &[RootReport]) -> Vec<Seen> {
    reports
        .iter()
        .map(|report| match &report.state {
            RootState::Accepted(root) => Seen::Accepted {
                is_link: root.is_link(),
            },
            RootState::Duplicate { of } => Seen::Duplicate(*of),
            RootState::Missing => Seen::Missing,
            RootState::Denied => Seen::Denied,
            RootState::Invalid(error) => Seen::Invalid(*error),
            RootState::Unavailable(error) => Seen::Unavailable(*error),
        })
        .collect()
}

/// A synthetic home for the tests of the indexing pass, whose default root and root of
/// older versions hold one transcript each.
pub(crate) struct PassHome(Home);

impl PassHome {
    pub(crate) fn new() -> Self {
        let home = Home::new();
        make_root(&home.default_root());
        make_root(&home.legacy_root());
        Self(home)
    }

    pub(crate) fn default_root(&self) -> PathBuf {
        self.0.default_root()
    }

    pub(crate) fn legacy_root(&self) -> PathBuf {
        self.0.legacy_root()
    }

    /// The roots accepted with `config_dir` as the configuration directory, in order.
    pub(crate) fn accepted(&self, config_dir: Option<&Path>) -> Vec<super::AcceptedRoot> {
        self.0
            .resolve(config_dir)
            .into_iter()
            .filter_map(|report| match report.state {
                RootState::Accepted(root) => Some(root),
                _ => None,
            })
            .collect()
    }

    /// Writes `content` to the file at `path`, with the directories it needs.
    pub(crate) fn write(&self, path: &Path, content: &[u8]) {
        debug_assert!(path.starts_with(&self.0.home));
        write(path, content);
    }

    /// The gate of a pass over `roots`, with `config_dir` as the configuration
    /// directory.
    pub(crate) fn gate(
        &self,
        roots: &[super::AcceptedRoot],
        config_dir: Option<&Path>,
    ) -> crate::safefs::SafeFs {
        let real_paths: Vec<PathBuf> = roots
            .iter()
            .map(|root| root.real_path().to_path_buf())
            .collect();
        crate::safefs::SafeFs::new(&real_paths, self.0.deny(config_dir)).expect("valid roots")
    }
}
