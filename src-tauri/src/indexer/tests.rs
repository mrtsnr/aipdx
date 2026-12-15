use std::ffi::{OsStr, OsString};
use std::path::PathBuf;

use aipdx_core::index::service::{StartFailure, Startup};

use super::{BuildKind, LaunchInputs, startup};

const DATA_DIR: &str = "/data/io.example.app.dev";
const HOME: &str = "/home/someone";
const CONFIG_DIR: &str = "/elsewhere/claude";
const PROFILE_DIR: &str = "/elsewhere/anthropic";

/// Inputs with every directory found and every variable set, `AIPDX_DEV_INDEX` to
/// `dev_index`.
fn found(dev_index: Option<&str>) -> LaunchInputs {
    LaunchInputs {
        data_dir: Some(PathBuf::from(DATA_DIR)),
        home: Some(PathBuf::from(HOME)),
        claude_config_dir: Some(OsString::from(CONFIG_DIR)),
        anthropic_config_dir: Some(OsString::from(PROFILE_DIR)),
        dev_index: dev_index.map(OsString::from),
    }
}

fn started(inputs: LaunchInputs, build: BuildKind) -> Startup {
    startup(inputs, build).expect("the indexing starts")
}

/// Whether the startup indexes the roots of the home directory found by [`found`].
fn indexes_the_home(startup: &Startup) -> bool {
    let Some(dirs) = &startup.dirs else {
        return false;
    };
    assert_eq!(dirs.home, PathBuf::from(HOME));
    assert_eq!(
        dirs.claude_config_dir.as_deref(),
        Some(OsStr::new(CONFIG_DIR))
    );
    assert_eq!(dirs.anthropic_config_dir, Some(PathBuf::from(PROFILE_DIR)));
    true
}

#[test]
fn a_release_build_indexes_the_home_whatever_the_development_variable() {
    for value in [None, Some("1"), Some("0"), Some(""), Some("true")] {
        let startup = started(found(value), BuildKind::Release);
        assert_eq!(startup.data_dir, PathBuf::from(DATA_DIR), "{value:?}");
        assert!(indexes_the_home(&startup), "{value:?}");
    }
}

#[test]
fn a_development_build_indexes_the_home_only_when_the_variable_is_one() {
    assert!(indexes_the_home(&started(
        found(Some("1")),
        BuildKind::Development
    )));
    let others = [
        None,
        Some(""),
        Some("0"),
        Some("11"),
        Some("01"),
        Some(" 1"),
        Some("1 "),
        Some("1\n"),
        Some("true"),
        Some("yes"),
        Some("on"),
    ];
    for value in others {
        let startup = started(found(value), BuildKind::Development);
        assert_eq!(startup.data_dir, PathBuf::from(DATA_DIR), "{value:?}");
        assert!(startup.dirs.is_none(), "{value:?}");
    }
}

#[test]
fn a_development_build_without_the_variable_needs_no_home_directory() {
    let inputs = LaunchInputs {
        home: None,
        ..found(None)
    };
    let startup = started(inputs, BuildKind::Development);
    assert_eq!(startup.data_dir, PathBuf::from(DATA_DIR));
    assert!(startup.dirs.is_none());
}

#[test]
fn no_home_directory_fails_the_start_when_the_home_is_to_be_indexed() {
    for home in [None, Some(PathBuf::new())] {
        let release = LaunchInputs {
            home: home.clone(),
            ..found(None)
        };
        assert_eq!(
            startup(release, BuildKind::Release).err(),
            Some(StartFailure::NoHomeDir),
            "{home:?}"
        );
        let development = LaunchInputs {
            home: home.clone(),
            ..found(Some("1"))
        };
        assert_eq!(
            startup(development, BuildKind::Development).err(),
            Some(StartFailure::NoHomeDir),
            "{home:?}"
        );
    }
}

#[test]
fn no_data_directory_fails_the_start_whatever_else_is_found() {
    for data_dir in [None, Some(PathBuf::new())] {
        for build in [BuildKind::Release, BuildKind::Development] {
            for home in [Some(PathBuf::from(HOME)), None] {
                for dev_index in [None, Some("1")] {
                    let inputs = LaunchInputs {
                        data_dir: data_dir.clone(),
                        home: home.clone(),
                        ..found(dev_index)
                    };
                    assert_eq!(
                        startup(inputs, build).err(),
                        Some(StartFailure::NoDataDir),
                        "{data_dir:?} {build:?} {home:?} {dev_index:?}"
                    );
                }
            }
        }
    }
}

#[test]
fn empty_configuration_variables_count_as_unset() {
    let inputs = LaunchInputs {
        claude_config_dir: Some(OsString::new()),
        anthropic_config_dir: Some(OsString::new()),
        ..found(None)
    };
    let dirs = started(inputs, BuildKind::Release)
        .dirs
        .expect("the home is indexed");
    assert_eq!(dirs.home, PathBuf::from(HOME));
    assert_eq!(dirs.claude_config_dir, None);
    assert_eq!(dirs.anthropic_config_dir, None);
}

#[test]
fn unset_configuration_variables_stay_unset() {
    let inputs = LaunchInputs {
        claude_config_dir: None,
        anthropic_config_dir: None,
        ..found(Some("1"))
    };
    let dirs = started(inputs, BuildKind::Development)
        .dirs
        .expect("the home is indexed");
    assert_eq!(dirs.claude_config_dir, None);
    assert_eq!(dirs.anthropic_config_dir, None);
}

#[test]
fn a_debug_build_is_a_development_build() {
    if cfg!(debug_assertions) {
        assert_eq!(BuildKind::current(), BuildKind::Development);
    }
}
