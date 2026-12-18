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
    use std::os::unix::fs::symlink;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::AtomicBool;

    use rusqlite::Connection;
    use rusqlite::types::ValueRef;
    use serde_json::json;
    use tempfile::TempDir;

    use super::super::{GateError, HomeDirs, PassGate, default_pass_gate, pass_gate};
    use crate::dto::project::ProjectListRequest;
    use crate::dto::session::{SessionListRequest, SessionRequest};
    use crate::index::db::IndexDb;
    use crate::index::query::{
        MESSAGE_PAGE_MAX, SESSION_PAGE_MAX, get_session, list_projects, list_sessions,
    };
    use crate::index::scan::{DiscoveryCounts, RootCandidate, RootOrigin, RootReport, RootState};
    use crate::index::write::{FileCounts, Indexer, PassReport};
    use crate::safefs::{SafeFsError, SourceKind};

    /// A name that no output may show.
    const CANARY: &str = "canary-77c1-home";
    const TRANSCRIPT: &str = "projects/-w/0a1b2c3d-4e5f-6789-abcd-ef0123456789.jsonl";
    /// The directories of a configuration root that the deny list keeps from reading.
    const SECRET_DIRS: [&str; 5] = ["daemon", "jobs", "state", "shell-snapshots", "file-history"];
    /// The text of every secret file: no gate may open one and no index may hold it.
    const SECRET: &str = "canary-6b2f-secret";
    /// The text of the transcript of a given root, which the pass reads.
    const READABLE: &str = "readable-given-transcript";
    /// Every table of a database.
    const TABLES_SQL: &str = "SELECT name FROM sqlite_schema WHERE type = 'table' ORDER BY name";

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

    /// Candidates named by the caller, all from the configuration directory variable.
    fn given(paths: impl IntoIterator<Item = PathBuf>) -> Vec<RootCandidate> {
        paths
            .into_iter()
            .map(|path| RootCandidate {
                path,
                origin: RootOrigin::Env,
            })
            .collect()
    }

    /// The directory the home directory and the data directory are in.
    fn base(home: &Home) -> PathBuf {
        home.data.parent().expect("a base").to_path_buf()
    }

    /// The default roots of `home.dirs(config)`: the root in the home directory, the
    /// configuration directory and the root of older versions.
    fn default_roots(home: &Home, config: &Path) -> [PathBuf; 3] {
        [
            home.home.join(".claude"),
            config.to_path_buf(),
            home.home.join(".config").join("claude"),
        ]
    }

    /// The name of the transcript of the session numbered `n`.
    fn session_file(n: usize) -> String {
        format!("0a1b2c3d-4e5f-6789-abcd-{n:012}.jsonl")
    }

    /// Writes a transcript of one user line that says `text`, in a working directory
    /// named after it, at `path`, its directories included.
    fn put_transcript(path: &Path, text: &str) {
        let line = json!({"type": "user", "cwd": format!("/{text}"),
                          "timestamp": "2026-01-02T03:04:05Z", "message": {"content": text}});
        fs::create_dir_all(path.parent().expect("a parent")).expect("directories");
        fs::write(path, format!("{line}\n")).expect("a transcript");
    }

    fn link(target: &Path, link: &Path) {
        fs::create_dir_all(link.parent().expect("a parent")).expect("directories");
        symlink(target, link).expect("a link");
    }

    /// Links from a given root into one secret directory of a default root.
    struct LinkedSecret {
        /// The secret directory, for the messages of failed checks.
        secret_dir: PathBuf,
        /// A transcript of the given root that is a link to a secret file.
        file: PathBuf,
        /// A project directory of the given root that is a link to a secret directory.
        project: PathBuf,
        /// A transcript reached through `project`.
        through_project: PathBuf,
    }

    /// Puts a secret transcript in every secret directory of every default root of
    /// `home.dirs(config)`, and links to each from the given root `given`: a link to
    /// the file in a project directory, and a link to its directory in place of a
    /// project directory.
    fn link_every_secret(home: &Home, config: &Path, given: &Path) -> Vec<LinkedSecret> {
        let projects = given.join("projects");
        let secret_dirs = default_roots(home, config)
            .into_iter()
            .flat_map(|root| SECRET_DIRS.map(|dir| root.join(dir)));
        secret_dirs
            .enumerate()
            .map(|(n, secret_dir)| {
                let name = session_file(n);
                let secret_project = secret_dir.join("-p");
                put_transcript(&secret_project.join(&name), SECRET);
                let file = projects.join("-w").join(&name);
                link(&secret_project.join(&name), &file);
                let project = projects.join(format!("-linked-{n}"));
                link(&secret_project, &project);
                LinkedSecret {
                    secret_dir,
                    through_project: project.join(&name),
                    file,
                    project,
                }
            })
            .collect()
    }

    /// A home directory whose default root holds secret transcripts in three of its
    /// secret directories, and three given roots: one with a transcript to read, a
    /// link to a secret file and a link to a secret project directory; one whose
    /// transcript directory is a link into a secret directory; one that is a link to a
    /// directory inside a secret directory.
    fn home_with_linked_secrets() -> (Home, Vec<RootCandidate>) {
        let home = Home::new();
        let base = base(&home);
        let default = home.home.join(".claude");
        let snapshot = default.join("shell-snapshots").join("snapshot.jsonl");
        put_transcript(&snapshot, SECRET);
        let history = default.join("file-history").join("p");
        put_transcript(&history.join("-s").join(session_file(1)), SECRET);
        let job_root = default.join("jobs").join("root");
        put_transcript(&job_root.join("projects/-s").join(session_file(2)), SECRET);
        let readable = base.join("readable");
        let projects = readable.join("projects");
        put_transcript(&projects.join("-w").join(session_file(3)), READABLE);
        link(&snapshot, &projects.join("-w").join(session_file(4)));
        link(&history.join("-s"), &projects.join("-s"));
        let through = base.join("through");
        link(&history, &through.join("projects"));
        let linked = base.join("linked");
        link(&job_root, &linked);
        (home, given([readable, through, linked]))
    }

    /// What a pass over given roots left behind.
    struct Indexed {
        /// The roots accepted.
        roots: usize,
        /// What became of the other candidates.
        not_accepted: Vec<(RootOrigin, String)>,
        report: PassReport,
        /// Every value of every table of the index, as text.
        stored: Vec<String>,
        /// The answers of the queries for the projects, the sessions and each session,
        /// as JSON.
        answers: Vec<String>,
    }

    /// Runs one pass over `candidates`, with the default roots of `home` and an index
    /// in `data_dir`.
    fn index_over(home: &Home, data_dir: &Path, candidates: &[RootCandidate]) -> Indexed {
        let mut db = IndexDb::open(data_dir).expect("the index");
        let gate = pass_gate(candidates, &home.dirs(None), db.data_dir()).expect("the gate");
        let not_accepted = states(&gate.not_accepted);
        let roots = gate.roots.len();
        let mut writer = db.take_writer().expect("the writer");
        let report = Indexer::new(writer.connection(), &gate.gate)
            .run(gate.roots, &AtomicBool::new(false), &mut |_| {})
            .expect("a pass");
        let readers = db.reader_pool();
        let reader = readers.get().expect("a reader");
        Indexed {
            roots,
            not_accepted,
            report,
            stored: stored_values(writer.connection()),
            answers: answers(reader.connection()),
        }
    }

    fn stored_values(conn: &Connection) -> Vec<String> {
        let mut tables = conn.prepare(TABLES_SQL).expect("the tables");
        let names: Vec<String> = tables
            .query_map([], |row| row.get(0))
            .expect("the names")
            .collect::<Result<_, _>>()
            .expect("the names");
        names
            .iter()
            .flat_map(|name| table_values(conn, name))
            .collect()
    }

    fn table_values(conn: &Connection, table: &str) -> Vec<String> {
        let mut statement = conn
            .prepare(&format!("SELECT * FROM \"{table}\""))
            .expect("a table");
        let width = statement.column_count();
        let mut rows = statement.query([]).expect("the rows");
        let mut values = Vec::new();
        while let Some(row) = rows.next().expect("a row") {
            let row_values = (0..width).map(|index| text_of(row.get_ref(index).expect("a value")));
            values.extend(row_values);
        }
        values
    }

    fn text_of(value: ValueRef<'_>) -> String {
        match value {
            ValueRef::Null => String::new(),
            ValueRef::Integer(number) => number.to_string(),
            ValueRef::Real(number) => number.to_string(),
            ValueRef::Text(bytes) | ValueRef::Blob(bytes) => {
                String::from_utf8_lossy(bytes).into_owned()
            }
        }
    }

    fn answers(conn: &Connection) -> Vec<String> {
        let projects =
            list_projects(conn, &ProjectListRequest { root_id: None }).expect("projects");
        let sessions = SessionListRequest {
            project_id: None,
            root_id: None,
            cursor: None,
            limit: SESSION_PAGE_MAX,
        };
        let sessions = list_sessions(conn, &sessions).expect("sessions");
        let mut answers = vec![to_json(&projects), to_json(&sessions)];
        for session in &sessions.items {
            let request = SessionRequest {
                id: session.id.clone(),
                agent_id: None,
                cursor: None,
                limit: MESSAGE_PAGE_MAX,
            };
            answers.push(to_json(&get_session(conn, &request).expect("a session")));
        }
        answers
    }

    fn to_json(value: &impl serde::Serialize) -> String {
        serde_json::to_string(value).expect("json")
    }

    /// Checks that no text holds the secret, and that some holds the readable
    /// transcript.
    fn assert_only_readable(texts: &[String]) {
        for text in texts {
            assert!(!text.contains(SECRET), "{text}");
        }
        assert!(texts.iter().any(|text| text.contains(READABLE)));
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
    fn given_roots_keep_the_secret_directories_of_every_default_root_denied() {
        let home = Home::new();
        let config = base(&home).join("config");
        let readable = base(&home).join("readable");
        let transcript = home.make_root(&readable);
        let linked = link_every_secret(&home, &config, &readable);
        assert_eq!(linked.len(), SECRET_DIRS.len() * 3);
        let alone = given([readable.clone()]);
        let with_defaults = given([readable].into_iter().chain(default_roots(&home, &config)));
        for candidates in [alone, with_defaults] {
            let gate =
                pass_gate(&candidates, &home.dirs(config.to_str()), &home.data).expect("the gate");
            assert_eq!(gate.roots.len(), candidates.len());
            assert!(gate.gate.open(&transcript).is_ok());
            let project = transcript.parent().expect("a project directory");
            assert!(gate.gate.list_dir(SourceKind::Transcript, project).is_ok());
            for secret in &linked {
                let at = &secret.secret_dir;
                let denied = Some(SafeFsError::Denied);
                assert_eq!(gate.gate.open(&secret.file).err(), denied, "{at:?}");
                let listed = gate.gate.list_dir(SourceKind::Transcript, &secret.project);
                assert_eq!(listed.err(), denied, "{at:?}");
                let opened = gate.gate.open(&secret.through_project);
                assert_eq!(opened.err(), denied, "{at:?}");
            }
        }
    }

    #[test]
    fn a_given_root_in_or_through_a_secret_directory_of_a_default_root_is_denied() {
        let home = Home::new();
        let base = base(&home);
        let config = base.join("config");
        let [default, _, legacy] = default_roots(&home, &config);
        let inside = default.join("state").join("root");
        home.make_root(&inside);
        let job_root = legacy.join("jobs").join("root");
        home.make_root(&job_root);
        let through = base.join("through");
        link(&job_root.join("projects"), &through.join("projects"));
        let history_root = config.join("file-history").join("root");
        home.make_root(&history_root);
        let linked = base.join("linked");
        link(&history_root, &linked);
        let readable = base.join("readable");
        let transcript = home.make_root(&readable);
        let refused = [inside, through, linked];
        let candidates = given(refused.iter().cloned().chain([readable]));
        let gate =
            pass_gate(&candidates, &home.dirs(config.to_str()), &home.data).expect("the gate");
        assert_eq!(origins(&gate), [RootOrigin::Env]);
        let denied = (RootOrigin::Env, "denied".to_owned());
        assert_eq!(
            states(&gate.not_accepted),
            [denied.clone(), denied.clone(), denied]
        );
        assert!(gate.gate.open(&transcript).is_ok());
        for root in &refused {
            let opened = gate.gate.open(&root.join(TRANSCRIPT));
            assert_eq!(opened.err(), Some(SafeFsError::NotAllowed), "{root:?}");
        }
    }

    #[test]
    fn a_given_root_in_a_secret_directory_of_another_given_root_is_denied() {
        let home = Home::new();
        let outer = base(&home).join("outer");
        let transcript = home.make_root(&outer);
        let inner = outer.join("shell-snapshots").join("root");
        home.make_root(&inner);
        let candidates = given([outer, inner.clone()]);
        let gate = pass_gate(&candidates, &home.dirs(None), &home.data).expect("the gate");
        assert_eq!(origins(&gate), [RootOrigin::Env]);
        assert_eq!(
            states(&gate.not_accepted),
            [(RootOrigin::Env, "denied".to_owned())]
        );
        assert!(gate.gate.open(&transcript).is_ok());
        let secret = inner.join(TRANSCRIPT);
        assert_eq!(gate.gate.open(&secret).err(), Some(SafeFsError::NotAllowed));
        let linked = transcript.with_file_name(session_file(0));
        link(&secret, &linked);
        assert_eq!(gate.gate.open(&linked).err(), Some(SafeFsError::Denied));
    }

    #[test]
    fn a_pass_over_given_roots_indexes_no_secret_of_the_default_root() {
        let (home, candidates) = home_with_linked_secrets();
        let indexed = index_over(&home, &home.data, &candidates);
        assert_only_readable(&indexed.stored);
        assert_only_readable(&indexed.answers);
        assert_eq!(indexed.roots, 1);
        let denied = (RootOrigin::Env, "denied".to_owned());
        assert_eq!(indexed.not_accepted, [denied.clone(), denied]);
        let report = &indexed.report;
        let read = FileCounts {
            read_to_end: 1,
            ..FileCounts::default()
        };
        assert_eq!(report.files, read);
        // The two links of the readable root are counted, not followed: its transcript
        // directory and its project directory are not listed whole.
        let seen = DiscoveryCounts {
            links: 2,
            unlisted_transcript_dirs: 1,
            unlisted_project_dirs: 1,
            ..DiscoveryCounts::default()
        };
        assert_eq!(report.plan.discovery, seen);
        assert_eq!(report.messages, 1);
    }

    #[test]
    fn a_pass_given_the_default_root_as_well_reads_the_same() {
        let (home, candidates) = home_with_linked_secrets();
        let alone = index_over(&home, &home.data, &candidates);
        let default = RootCandidate {
            path: home.home.join(".claude"),
            origin: RootOrigin::Default,
        };
        let with_default: Vec<RootCandidate> = candidates.into_iter().chain([default]).collect();
        let other_data = base(&home).join("other-data");
        fs::create_dir_all(&other_data).expect("a data directory");
        // The default root is now both a candidate and a default root of the context:
        // the pass reads what it read without it, and the root, which holds no
        // transcript directory, adds nothing but itself.
        let both = index_over(&home, &other_data, &with_default);
        for indexed in [&alone, &both] {
            assert_only_readable(&indexed.stored);
            assert_only_readable(&indexed.answers);
        }
        assert_eq!(both.roots, alone.roots + 1);
        assert_eq!(both.not_accepted, alone.not_accepted);
        assert_eq!(both.report, alone.report);
        assert_eq!(both.answers, alone.answers);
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
