use std::cell::RefCell;
use std::collections::BTreeSet;
use std::ffi::{OsStr, OsString};
use std::path::PathBuf;

use aipdx_core::index::service::{StartFailure, Startup};

use super::{BuildKind, LaunchInputs, launch_inputs, startup};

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

/// An environment that holds `variables` and nothing else, and notes every name it is
/// asked for in `asked`.
fn environment<'a>(
    variables: &'a [(&'a str, OsString)],
    asked: &'a RefCell<BTreeSet<String>>,
) -> impl Fn(&'static str) -> Option<OsString> + 'a {
    move |name| {
        asked.borrow_mut().insert(name.to_owned());
        variables
            .iter()
            .find(|(set, _)| *set == name)
            .map(|(_, value)| value.clone())
    }
}

/// The inputs of a launch that finds the data and home directories and `variables`.
fn inputs_with(variables: &[(&str, OsString)]) -> LaunchInputs {
    let asked = RefCell::new(BTreeSet::new());
    launch_inputs(
        Some(PathBuf::from(DATA_DIR)),
        Some(PathBuf::from(HOME)),
        environment(variables, &asked),
    )
}

#[test]
fn the_launch_reads_the_three_variables_by_name() {
    let asked = RefCell::new(BTreeSet::new());
    let inputs = launch_inputs(None, None, environment(&[], &asked));
    assert_eq!(inputs, LaunchInputs::default());
    let names: Vec<String> = asked.into_inner().into_iter().collect();
    assert_eq!(
        names,
        [
            "AIPDX_DEV_INDEX",
            "ANTHROPIC_CONFIG_DIR",
            "CLAUDE_CONFIG_DIR"
        ]
    );
}

#[test]
fn each_variable_and_directory_goes_to_its_own_field() {
    let inputs = inputs_with(&[
        ("CLAUDE_CONFIG_DIR", OsString::from(CONFIG_DIR)),
        ("ANTHROPIC_CONFIG_DIR", OsString::from(PROFILE_DIR)),
        ("AIPDX_DEV_INDEX", OsString::from("1")),
    ]);
    assert_eq!(inputs, found(Some("1")));
    let alone = [
        ("CLAUDE_CONFIG_DIR", CONFIG_DIR),
        ("ANTHROPIC_CONFIG_DIR", PROFILE_DIR),
        ("AIPDX_DEV_INDEX", "1"),
    ];
    for (name, value) in alone {
        let inputs = inputs_with(&[(name, OsString::from(value))]);
        let set = [
            ("CLAUDE_CONFIG_DIR", &inputs.claude_config_dir),
            ("ANTHROPIC_CONFIG_DIR", &inputs.anthropic_config_dir),
            ("AIPDX_DEV_INDEX", &inputs.dev_index),
        ];
        for (field, held) in set {
            let expected = (field == name).then(|| OsString::from(value));
            assert_eq!(held, &expected, "{name} set, field of {field}");
        }
        assert_eq!(inputs.data_dir, Some(PathBuf::from(DATA_DIR)), "{name}");
        assert_eq!(inputs.home, Some(PathBuf::from(HOME)), "{name}");
    }
}

#[test]
fn variables_of_other_names_are_not_taken() {
    let inputs = inputs_with(&[
        ("aipdx_dev_index", OsString::from("1")),
        ("AIPDX_DEV_INDEX ", OsString::from("1")),
        ("CLAUDE_CONFIG", OsString::from(CONFIG_DIR)),
        ("ANTHROPIC_CONFIG", OsString::from(PROFILE_DIR)),
    ]);
    assert_eq!(inputs.claude_config_dir, None);
    assert_eq!(inputs.anthropic_config_dir, None);
    assert_eq!(inputs.dev_index, None);
}

#[test]
fn the_variable_from_the_environment_turns_the_indexing_on_only_when_it_is_one() {
    let mut values = vec![
        (Some(OsString::from("1")), true),
        (Some(OsString::from(" 1")), false),
        (Some(OsString::from("1\n")), false),
        (Some(OsString::from("true")), false),
        (Some(OsString::from("01")), false),
        (Some(OsString::new()), false),
        (None, false),
    ];
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStringExt;
        values.push((Some(OsString::from_vec(vec![0xff])), false));
        values.push((Some(OsString::from_vec(vec![b'1', 0xff])), false));
    }
    for (value, indexes) in values {
        let variables: Vec<(&str, OsString)> = value
            .iter()
            .map(|value| ("AIPDX_DEV_INDEX", value.clone()))
            .collect();
        let startup = started(inputs_with(&variables), BuildKind::Development);
        assert_eq!(startup.dirs.is_some(), indexes, "{value:?}");
    }
}

#[test]
fn empty_variables_from_the_environment_count_as_unset() {
    let inputs = inputs_with(&[
        ("CLAUDE_CONFIG_DIR", OsString::new()),
        ("ANTHROPIC_CONFIG_DIR", OsString::new()),
    ]);
    let dirs = started(inputs, BuildKind::Release)
        .dirs
        .expect("the home is indexed");
    assert_eq!(dirs.claude_config_dir, None);
    assert_eq!(dirs.anthropic_config_dir, None);
}

#[test]
fn a_relative_data_directory_counts_as_not_found() {
    for build in [BuildKind::Release, BuildKind::Development] {
        let inputs = LaunchInputs {
            data_dir: Some(PathBuf::from("relhome/.local/share/io.example.app.dev")),
            ..found(Some("1"))
        };
        assert_eq!(
            startup(inputs, build).err(),
            Some(StartFailure::NoDataDir),
            "{build:?}"
        );
    }
}

#[test]
fn a_relative_home_directory_counts_as_not_found_when_the_home_is_to_be_indexed() {
    let relative = || LaunchInputs {
        home: Some(PathBuf::from("relhome")),
        ..found(Some("1"))
    };
    assert_eq!(
        startup(relative(), BuildKind::Release).err(),
        Some(StartFailure::NoHomeDir)
    );
    assert_eq!(
        startup(relative(), BuildKind::Development).err(),
        Some(StartFailure::NoHomeDir)
    );
    let unindexed = LaunchInputs {
        dev_index: None,
        ..relative()
    };
    assert!(started(unindexed, BuildKind::Development).dirs.is_none());
}
