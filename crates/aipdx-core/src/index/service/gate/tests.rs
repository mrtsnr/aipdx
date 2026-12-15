//! Tests of the gate of a pass. On every platform: which paths the deny list context
//! takes. On Unix: the roots and the gate built in a temporary home directory.

use std::path::PathBuf;

use crate::safefs::fits_deny_context;

/// Longest path the deny list context takes, in bytes.
const MAX_PATH: usize = 4096;
/// Longest name in a path the deny list context takes, in bytes.
const MAX_NAME: usize = 255;

#[test]
fn a_path_fits_the_context_when_absolute_short_and_without_parent_steps() {
    let base = std::env::temp_dir();
    let top = base.ancestors().last().expect("a top").to_path_buf();
    let paths = [
        (base.clone(), true),
        (base.join("n".repeat(MAX_NAME)), true),
        (base.join(".").join("x"), true),
        (PathBuf::new(), false),
        (PathBuf::from("relative"), false),
        (PathBuf::from("a").join("..").join("b"), false),
        (base.join("..").join("b"), false),
        (top, false),
        (base.join("n".repeat(MAX_NAME + 1)), false),
        (base.join("d/".repeat(MAX_PATH / 2)), false),
    ];
    for (path, fits) in paths {
        assert_eq!(fits_deny_context(&path), fits, "{path:?}");
    }
}

#[cfg(unix)]
mod on_disk {
    use std::ffi::OsString;
    use std::fs;
    use std::path::{Path, PathBuf};

    use tempfile::TempDir;

    use super::super::{GateError, HomeDirs, PassGate, default_pass_gate, pass_gate};
    use crate::index::scan::{RootCandidate, RootOrigin, RootReport, RootState};
    use crate::safefs::SafeFsError;

    /// A name that no output may show.
    const CANARY: &str = "canary-77c1-home";
    const TRANSCRIPT: &str = "projects/-w/0a1b2c3d-4e5f-6789-abcd-ef0123456789.jsonl";

    /// A home directory and a data directory in a temporary directory.
    struct Home {
        _dir: TempDir,
        home: PathBuf,
        data: PathBuf,
    }

    impl Home {
        fn new() -> Self {
            let dir = tempfile::tempdir().expect("temporary directory");
            let base = dir.path().canonicalize().expect("canonical");
            let home = base.join(CANARY);
            let data = base.join("data");
            for path in [&home, &data, &home.join(".ssh")] {
                fs::create_dir_all(path).expect("directory");
            }
            Self {
                _dir: dir,
                home,
                data,
            }
        }

        fn dirs(&self, claude_config_dir: Option<&str>) -> HomeDirs {
            HomeDirs {
                home: self.home.clone(),
                claude_config_dir: claude_config_dir.map(OsString::from),
                anthropic_config_dir: None,
            }
        }

        /// Puts a transcript below `root`.
        fn make_root(&self, root: &Path) -> PathBuf {
            let path = root.join(TRANSCRIPT);
            fs::create_dir_all(path.parent().expect("a parent")).expect("directories");
            fs::write(&path, "{}\n").expect("a transcript");
            path
        }

        fn gate(&self, claude_config_dir: Option<&str>) -> Result<PassGate, GateError> {
            default_pass_gate(&self.dirs(claude_config_dir), &self.data)
        }
    }

    /// What became of each candidate, in order.
    fn states(reports: &[RootReport]) -> Vec<(RootOrigin, String)> {
        reports
            .iter()
            .map(|report| {
                let state = match &report.state {
                    RootState::Accepted(_) => "accepted".to_owned(),
                    RootState::Duplicate { of } => format!("duplicate of {of}"),
                    RootState::Missing => "missing".to_owned(),
                    RootState::Denied => "denied".to_owned(),
                    RootState::Invalid(error) => format!("invalid: {error:?}"),
                    RootState::Unavailable(error) => format!("unavailable: {error:?}"),
                };
                (report.origin, state)
            })
            .collect()
    }

    fn origins(gate: &PassGate) -> Vec<RootOrigin> {
        gate.roots.iter().map(|root| root.origin()).collect()
    }

    #[test]
    fn each_candidate_is_accepted_or_reported_missing_or_refused() {
        let home = Home::new();
        let transcript = home.make_root(&home.home.join(".claude"));
        let refused = home.home.join(".ssh").join("claude");
        home.make_root(&refused);
        let gate = home.gate(refused.to_str()).expect("the gate of the roots");
        assert_eq!(origins(&gate), [RootOrigin::Default]);
        assert_eq!(
            states(&gate.not_accepted),
            [
                (RootOrigin::Env, "denied".to_owned()),
                (RootOrigin::XdgLegacy, "missing".to_owned()),
            ]
        );
        assert!(gate.gate.open(&transcript).is_ok());
        let secret = refused.join(TRANSCRIPT);
        assert_eq!(gate.gate.open(&secret).err(), Some(SafeFsError::NotAllowed));
    }

    #[test]
    fn candidates_the_context_cannot_take_are_left_out() {
        let home = Home::new();
        home.make_root(&home.home.join(".claude"));
        home.make_root(&home.home.join(".config").join("claude"));
        let gate = home
            .gate(Some("relative/claude"))
            .expect("a relative configuration directory leaves the others");
        assert_eq!(origins(&gate), [RootOrigin::Default, RootOrigin::XdgLegacy]);
        assert_eq!(
            states(&gate.not_accepted),
            [(
                RootOrigin::Env,
                format!("invalid: {:?}", SafeFsError::InvalidPath)
            )]
        );
    }

    #[test]
    fn a_home_without_roots_gives_a_gate_for_none() {
        let home = Home::new();
        let gate = home.gate(Some("")).expect("a gate for no root");
        assert!(gate.roots.is_empty());
        assert_eq!(
            states(&gate.not_accepted),
            [
                (RootOrigin::Default, "missing".to_owned()),
                (RootOrigin::XdgLegacy, "missing".to_owned()),
            ]
        );
    }

    #[test]
    fn the_index_files_of_the_data_directory_stay_refused() {
        let home = Home::new();
        let root = home.home.join(".claude");
        home.make_root(&root);
        let gate = home.gate(None).expect("the gate");
        let index_file = root.join("projects").join("-w").join("index.db.jsonl");
        fs::write(&index_file, "{}\n").expect("a file");
        assert!(gate.gate.open(&index_file).is_ok());
        let linked = root.join("projects").join("-w").join("linked.jsonl");
        std::os::unix::fs::symlink(home.data.join("index.db"), &linked).expect("a link");
        fs::write(home.data.join("index.db"), "{}\n").expect("an index file");
        assert_eq!(gate.gate.open(&linked).err(), Some(SafeFsError::Denied));
    }

    #[test]
    fn given_candidates_are_read_in_place_of_the_defaults() {
        let home = Home::new();
        home.make_root(&home.home.join(".claude"));
        let elsewhere = home.data.parent().expect("a base").join("elsewhere");
        let transcript = home.make_root(&elsewhere);
        let candidates = [RootCandidate {
            path: elsewhere,
            origin: RootOrigin::Env,
        }];
        let gate = pass_gate(&candidates, &home.dirs(None), &home.data).expect("the gate");
        assert_eq!(origins(&gate), [RootOrigin::Env]);
        assert!(gate.not_accepted.is_empty());
        assert!(gate.gate.open(&transcript).is_ok());
        let default = home.home.join(".claude").join(TRANSCRIPT);
        assert_eq!(
            gate.gate.open(&default).err(),
            Some(SafeFsError::NotAllowed)
        );
    }

    #[test]
    fn a_context_the_deny_list_refuses_reads_nothing() {
        let home = Home::new();
        home.make_root(&home.home.join(".claude"));
        let relative_home = HomeDirs {
            home: PathBuf::from(CANARY),
            ..home.dirs(None)
        };
        let relative_profiles = HomeDirs {
            anthropic_config_dir: Some(PathBuf::from(CANARY)),
            ..home.dirs(None)
        };
        for dirs in [relative_home, relative_profiles] {
            let error = default_pass_gate(&dirs, &home.data).expect_err("a refused context");
            assert_eq!(error, GateError::Context);
        }
        let error = default_pass_gate(&home.dirs(None), Path::new(CANARY))
            .expect_err("a relative data directory");
        assert_eq!(error, GateError::Context);
    }

    #[test]
    fn errors_and_debug_output_name_no_path() {
        let home = Home::new();
        home.make_root(&home.home.join(".claude"));
        let gate = home.gate(Some(CANARY)).expect("the gate");
        let errors = [
            GateError::Context,
            GateError::Gate(SafeFsError::Denied),
            GateError::Gate(SafeFsError::Io(std::io::ErrorKind::Other)),
        ];
        let mut printed = vec![format!("{gate:?}")];
        for error in errors {
            printed.extend([format!("{error:?}"), error.to_string()]);
        }
        for text in &printed {
            for secret in [CANARY, "/", ".claude"] {
                assert!(!text.contains(secret), "{secret} in {text}");
            }
        }
        assert_eq!(printed[0], "PassGate { roots: 1, not_accepted: 2, .. }");
    }
}
