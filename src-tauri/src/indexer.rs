//! Starts the indexing of the transcript roots when the application launches, sends
//! its progress to the window and asks it to stop when the application exits.
//!
//! This is the only place that reads the environment for the index: the home
//! directory, the two configuration directory variables and the variable that lets a
//! development build index the transcript roots. The core reads none of them.

use std::ffi::{OsStr, OsString};
use std::path::PathBuf;
use std::sync::Arc;

use aipdx_core::dto::status::IndexProgress;
use aipdx_core::index::service::gate::HomeDirs;
use aipdx_core::index::service::{ProgressSink, StartFailure, Startup};
use tauri::{AppHandle, Emitter, Manager, Runtime};

use crate::identity;
use crate::state::AppState;

/// The event that carries each progress update of the indexing to the window, with an
/// `IndexProgress` payload.
pub const PROGRESS_EVENT: &str = "index://progress";

/// The variable that lets a development build index the transcript roots of its home
/// directory; any value but [`DEV_INDEX_ON`] leaves them alone.
pub const DEV_INDEX_VAR: &str = "AIPDX_DEV_INDEX";

/// The one value of [`DEV_INDEX_VAR`] that turns the indexing on.
const DEV_INDEX_ON: &str = "1";

/// The configuration directory variable of Claude Code.
const CLAUDE_CONFIG_DIR_VAR: &str = "CLAUDE_CONFIG_DIR";

/// The variable that moves the identity profiles away from the home directory.
const ANTHROPIC_CONFIG_DIR_VAR: &str = "ANTHROPIC_CONFIG_DIR";

/// Which kind of build runs, as the compilation of the binary decides; the
/// configuration that the build was given plays no part.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BuildKind {
    /// A release build that bundles its frontend, which indexes the transcript roots
    /// at every launch. Built with the development configuration, it uses the
    /// development data directory and still indexes them at every launch.
    Release,
    /// A debug build, or a build that loads the development server, which indexes them
    /// only when asked. These are the builds that the development identity is forced
    /// on.
    Development,
}

impl BuildKind {
    /// The kind of the running binary: development when it has debug assertions or
    /// loads the development server.
    #[must_use]
    pub const fn current() -> Self {
        Self::of(identity::binary_requires_dev_identity())
    }

    /// Development when `dev_identity` is set, release otherwise.
    #[must_use]
    pub const fn of(dev_identity: bool) -> Self {
        if dev_identity {
            Self::Development
        } else {
            Self::Release
        }
    }
}

/// What the launch reads from the path resolver and the environment; `None` where
/// nothing was found.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LaunchInputs {
    /// The data directory of the application.
    pub data_dir: Option<PathBuf>,
    /// The home directory of the user.
    pub home: Option<PathBuf>,
    /// The value of `CLAUDE_CONFIG_DIR`.
    pub claude_config_dir: Option<OsString>,
    /// The value of `ANTHROPIC_CONFIG_DIR`.
    pub anthropic_config_dir: Option<OsString>,
    /// The value of [`DEV_INDEX_VAR`].
    pub dev_index: Option<OsString>,
}

/// What the indexer is started with, given what the launch found. An empty value
/// counts as unset, and so does a data or home directory that is not an absolute path,
/// as the path resolver gives for a relative `HOME`: the index would land below
/// whatever the working directory is.
///
/// A release build indexes the roots of the home directory. A development build does
/// so only when [`DEV_INDEX_VAR`] is exactly `1`; otherwise it opens the index without
/// roots and writes nothing, and needs no home directory.
///
/// # Errors
/// [`StartFailure::NoDataDir`] without a data directory, whatever else is missing;
/// [`StartFailure::NoHomeDir`] when the roots are to be indexed and there is no home
/// directory.
pub fn startup(inputs: LaunchInputs, build: BuildKind) -> Result<Startup, StartFailure> {
    let data_dir = absolute(inputs.data_dir).ok_or(StartFailure::NoDataDir)?;
    if !indexes_roots(build, inputs.dev_index.as_deref()) {
        return Ok(Startup {
            data_dir,
            dirs: None,
        });
    }
    let home = absolute(inputs.home).ok_or(StartFailure::NoHomeDir)?;
    let dirs = HomeDirs {
        home,
        claude_config_dir: non_empty(inputs.claude_config_dir),
        anthropic_config_dir: non_empty(inputs.anthropic_config_dir).map(PathBuf::from),
    };
    Ok(Startup {
        data_dir,
        dirs: Some(dirs),
    })
}

/// What the launch finds: the data directory and the home directory that the path
/// resolver gives, and the variables that `env` gives for their names, as
/// [`std::env::var_os`] does.
#[must_use]
pub fn launch_inputs(
    data_dir: Option<PathBuf>,
    home: Option<PathBuf>,
    env: impl Fn(&'static str) -> Option<OsString>,
) -> LaunchInputs {
    LaunchInputs {
        data_dir,
        home,
        claude_config_dir: env(CLAUDE_CONFIG_DIR_VAR),
        anthropic_config_dir: env(ANTHROPIC_CONFIG_DIR_VAR),
        dev_index: env(DEV_INDEX_VAR),
    }
}

/// Reads the inputs of the launch and starts the indexing on a thread of its own,
/// without waiting for it.
///
/// # Panics
/// Panics when the builder did not manage an [`AppState`].
pub fn launch<R: Runtime>(app: &AppHandle<R>) {
    start(app, startup(read_inputs(app), BuildKind::current()));
}

/// Starts the indexing with `startup`, or fails its status with the reason.
///
/// # Panics
/// Panics when the builder did not manage an [`AppState`].
pub fn start<R: Runtime>(app: &AppHandle<R>, startup: Result<Startup, StartFailure>) {
    let state = app.state::<AppState>();
    match startup {
        Ok(startup) => state
            .index()
            .start(startup, Arc::new(EventSink { app: app.clone() })),
        Err(failure) => state.index().fail_to_start(failure),
    }
}

/// Asks the indexing to stop and returns at once: the application does not wait for
/// the indexer, whose committed work the next launch takes up.
pub fn stop<R: Runtime>(app: &AppHandle<R>) {
    if let Some(state) = app.try_state::<AppState>() {
        state.index().cancel();
    }
}

/// Sends each progress update to the window as [`PROGRESS_EVENT`].
struct EventSink<R: Runtime> {
    app: AppHandle<R>,
}

impl<R: Runtime> ProgressSink for EventSink<R> {
    fn send(&self, progress: IndexProgress) {
        // Best effort: a window that misses an update gets the same state from the
        // status command, and the error is dropped unread.
        let _ = self.app.emit(PROGRESS_EVENT, progress);
    }
}

/// The inputs of the launch, as the path resolver and the environment of the process
/// give them.
pub(crate) fn read_inputs<R: Runtime>(app: &AppHandle<R>) -> LaunchInputs {
    let paths = app.path();
    launch_inputs(
        paths.app_data_dir().ok(),
        paths.home_dir().ok(),
        std::env::var_os::<&'static str>,
    )
}

/// Whether a build of kind `build` indexes the transcript roots, given the value of
/// [`DEV_INDEX_VAR`].
fn indexes_roots(build: BuildKind, dev_index: Option<&OsStr>) -> bool {
    match build {
        BuildKind::Release => true,
        BuildKind::Development => dev_index == Some(OsStr::new(DEV_INDEX_ON)),
    }
}

/// `value` unless it is empty.
fn non_empty<T: AsRef<OsStr>>(value: Option<T>) -> Option<T> {
    value.filter(|value| !value.as_ref().is_empty())
}

/// `dir` when it is an absolute path; an empty one is not.
fn absolute(dir: Option<PathBuf>) -> Option<PathBuf> {
    dir.filter(|dir| dir.is_absolute())
}

#[cfg(test)]
mod tests;
