//! Runs the program over synthetic transcripts in temporary directories, with a
//! temporary home directory, a temporary working directory and a cleared environment:
//! never over the home directory, the transcripts or the data directory of the user.
//! Every run starts through [`program_in`], which one test checks in the code of this
//! file and another by running a program through it. Every directory of a
//! test has the canary in its path, as do the transcripts, their projects and their
//! working directories; every run checks that neither stdout nor stderr holds it.

use std::env;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU32, Ordering};

const BIN: &str = env!("CARGO_BIN_EXE_aipdx-cli");
/// Where the program finds the home directory.
#[cfg(not(windows))]
const HOME_VAR: &str = "HOME";
#[cfg(windows)]
const HOME_VAR: &str = "USERPROFILE";
/// Text that no output may hold.
const CANARY: &str = "canary";
/// Text of a transcript in a folder that is never read: no output and no file of the
/// index may hold it.
const SECRET: &str = "secretcanary";

/// Every name of a run that gets to the pass, in order.
const NAMES: [&str; 67] = [
    "roots_given",
    "roots_accepted",
    "roots_missing",
    "roots_duplicate",
    "roots_denied",
    "roots_invalid",
    "roots_unavailable",
    "progress_files_done",
    "progress_files_total",
    "progress_bytes_done",
    "progress_bytes_total",
    "progress_bad_lines",
    "scan_unchanged",
    "scan_gone",
    "scan_side_dirs",
    "scan_backup_copies",
    "scan_other_files",
    "scan_links",
    "scan_denied",
    "scan_non_utf_names",
    "scan_vanished",
    "scan_unlisted_transcript_dirs",
    "scan_unlisted_project_dirs",
    "files_read_to_end",
    "files_left_partial",
    "files_read_failed",
    "files_out_of_range",
    "files_marked_gone",
    "files_revived",
    "files_vanished_before_reading",
    "files_rewritten_key_changed",
    "files_rewritten_shrunk",
    "files_rewritten_missing_anchor",
    "files_rewritten_anchor_mismatch",
    "files_rewritten_head_mismatch",
    "files_rewritten_invalid_state",
    "files_changed",
    "files_refused",
    "files_too_large",
    "files_unsupported",
    "parsed_read",
    "parsed_unread",
    "parsed_blank",
    "parsed_issues",
    "parsed_unknown_types",
    "parsed_unknown_fields",
    "parsed_mismatched_fields",
    "parsed_unknown_block_types",
    "parsed_invalid_blocks",
    "parsed_dropped_blocks",
    "parsed_dropped_result_items",
    "parsed_unknown_iteration_types",
    "parsed_dropped_usage_entries",
    "messages_added",
    "blocks_added",
    "bad_lines",
    "parse_errors_added",
    "oversized_lines",
    "unparsed_times",
    "bytes_read",
    "lines_read",
    "commits",
    "roots_left_out",
    "stored_roots",
    "stored_db_bytes",
    "stored_truncated_blocks",
    "stored_truncated_tool_inputs",
];

/// Exit statuses, as the usage text names them.
const DONE: i32 = 0;
const OUTPUT_FAILED: i32 = 1;
const USAGE: i32 = 2;
const SETUP_FAILED: i32 = 3;
const INDEX_FAILED: i32 = 4;
const NO_ROOT_ACCEPTED: i32 = 5;

/// The line on stderr when stdout cannot be written.
const OUTPUT_FAILED_LINE: &str = "aipdx-cli: output.failed: the output could not be written\n";

/// What one run of the program gave.
struct Run {
    code: i32,
    stdout: String,
    stderr: String,
}

impl Run {
    /// The lines of stdout, each checked to be `name=number`, the name of lowercase
    /// letters and `_`, the number of digits.
    fn counts(&self) -> Vec<(String, u64)> {
        self.stdout
            .lines()
            .map(|line| {
                let (name, number) = line.split_once('=').expect("a name=number line");
                let word = name.bytes().all(|b| b.is_ascii_lowercase() || b == b'_');
                let digits = number.bytes().all(|b| b.is_ascii_digit());
                assert!(
                    word && digits && !name.is_empty() && !number.is_empty(),
                    "{line}"
                );
                (name.to_owned(), number.parse().expect("a count"))
            })
            .collect()
    }

    /// The counts, after checking that they carry every name in order.
    fn all_counts(&self) -> Vec<(String, u64)> {
        let counts = self.counts();
        let names: Vec<&str> = counts.iter().map(|(name, _)| name.as_str()).collect();
        assert_eq!(names, NAMES);
        counts
    }

    fn count(&self, name: &str) -> u64 {
        let counts = self.counts();
        let found = counts.iter().find(|(line, _)| line == name);
        found.unwrap_or_else(|| panic!("no line {name}")).1
    }

    /// Checks that the run printed every name in order, with the counts of `nonzero`
    /// and zero for every other one; `stored_db_bytes` is only checked to be above zero.
    fn expect_counts(&self, nonzero: &[(&str, u64)]) {
        for (name, count) in self.all_counts() {
            if name == "stored_db_bytes" {
                assert!(count > 0, "{name}");
                continue;
            }
            let expected = nonzero
                .iter()
                .find(|(line, _)| *line == name)
                .map_or(0, |n| n.1);
            assert_eq!(count, expected, "{name}");
        }
    }

    /// Checks the exit status, an empty stdout and the one error line.
    fn expect_failure(&self, code: i32, line: &str) {
        assert_eq!(
            (self.code, self.stdout.as_str()),
            (code, ""),
            "{}",
            self.stderr
        );
        assert_eq!(self.stderr, format!("aipdx-cli: {line}\n"));
    }
}

/// The one way the tests start a program: with nothing in its environment but the
/// home directory `home`, in the working directory `dir`.
fn program_in(program: &Path, home: &Path, dir: &Path) -> Command {
    let mut command = Command::new(program);
    command.env_clear().env(HOME_VAR, home).current_dir(dir);
    command
}

/// Runs `command` and checks that the canary is in neither of its outputs.
fn run(command: &mut Command) -> Run {
    let output = command.output().expect("the program runs");
    let run = Run {
        code: output.status.code().expect("an exit status"),
        stdout: String::from_utf8(output.stdout).expect("UTF-8 output"),
        stderr: String::from_utf8(output.stderr).expect("UTF-8 errors"),
    };
    for text in [&run.stdout, &run.stderr] {
        assert!(!text.to_lowercase().contains(CANARY), "{text}");
    }
    run
}

/// A new temporary directory with the canary in its name, removed when dropped.
struct Scratch {
    dir: PathBuf,
}

impl Scratch {
    fn new() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let dir = env::temp_dir().join(format!("aipdx-cli-{CANARY}-{}-{n}", std::process::id()));
        fs::remove_dir_all(&dir).ok();
        fs::create_dir_all(&dir).expect("a scratch directory");
        let dir = dir.canonicalize().expect("a canonical scratch directory");
        Self { dir }
    }

    fn path(&self, relative: &str) -> PathBuf {
        self.dir.join(relative)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        #[cfg(unix)]
        open_up(&self.dir);
        fs::remove_dir_all(&self.dir).ok();
    }
}

/// Gives every directory below `dir` its permissions back, so it can be removed.
#[cfg(unix)]
fn open_up(dir: &Path) {
    use std::os::unix::fs::PermissionsExt;

    fs::set_permissions(dir, fs::Permissions::from_mode(0o700)).ok();
    for entry in fs::read_dir(dir).into_iter().flatten().flatten() {
        if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
            open_up(&entry.path());
        }
    }
}

/// A mode that the program would make owner-only.
#[cfg(unix)]
const OPEN_MODE: u32 = 0o755;
/// The permission bits of a mode.
#[cfg(unix)]
const MODE_BITS: u32 = 0o777;

#[cfg(unix)]
fn set_mode(path: &Path, mode: u32) {
    use std::os::unix::fs::PermissionsExt;

    fs::set_permissions(path, fs::Permissions::from_mode(mode)).expect("a mode");
}

/// Takes every permission from `dir`; false when that does not keep this process
/// from listing it, as for a superuser.
#[cfg(unix)]
fn lock_out(dir: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;

    fs::set_permissions(dir, fs::Permissions::from_mode(0o000)).expect("no permissions");
    fs::read_dir(dir).is_err()
}

/// Session ids of the three transcripts.
const SESSIONS: [&str; 3] = [
    "00000000-0000-4000-8000-000000000001",
    "00000000-0000-4000-8000-000000000002",
    "00000000-0000-4000-8000-000000000003",
];
/// Session id of a link to a transcript.
const LINKED: &str = "00000000-0000-4000-8000-000000000009";
/// Longer than the stored text of a block keeps (64 KiB).
const LONG_TEXT: usize = 70_000;
/// Longer than the stored input of a tool call keeps (4 KiB).
const LONG_INPUT: usize = 5_000;

fn user_line(uuid: &str, project: &str) -> String {
    said(uuid, project, &format!("{CANARY} says hello"))
}

/// A line of the user in `project` with the text `text`.
fn said(uuid: &str, project: &str, text: &str) -> String {
    format!(
        r#"{{"type":"user","uuid":"{uuid}","timestamp":"2026-01-02T03:04:05Z","cwd":"/work/{CANARY}-{project}","message":{{"role":"user","content":"{text}"}}}}"#
    )
}

fn assistant_line(uuid: &str, parent: &str, content: &str) -> String {
    format!(
        r#"{{"type":"assistant","uuid":"{uuid}","parentUuid":"{parent}","timestamp":"2026-01-02T03:04:06Z","message":{{"id":"msg-{uuid}","model":"model-x","role":"assistant","content":[{content}]}}}}"#
    )
}

/// A home directory and two roots: root `a` holds two projects with a session each,
/// of two lines and one line, root `b` one project with a session of two lines whose
/// two text blocks and tool input are all longer than what the index keeps of them.
/// Five messages, seven blocks, three of them cut, one a tool input.
struct Fixture {
    scratch: Scratch,
    home: PathBuf,
    root_a: PathBuf,
    root_b: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let scratch = Scratch::new();
        let home = scratch.path("home");
        fs::create_dir_all(&home).expect("a home directory");
        let fixture = Self {
            root_a: scratch.path("roots/a"),
            root_b: scratch.path("roots/b"),
            scratch,
            home,
        };
        let answer = format!(r#"{{"type":"text","text":"{CANARY} answers"}}"#);
        let long_text = format!(
            r#"{{"type":"text","text":"{CANARY}{}"}}"#,
            "x".repeat(LONG_TEXT)
        );
        let long = format!(
            r#"{long_text},{long_text},{{"type":"tool_use","id":"toolu-1","name":"Bash","input":{{"command":"{CANARY}{}"}}}}"#,
            "y".repeat(LONG_INPUT)
        );
        let a1 = [user_line("u1", "p1"), assistant_line("u2", "u1", &answer)];
        fixture.write(&fixture.root_a, "p1", SESSIONS[0], &a1);
        fixture.write(&fixture.root_a, "p2", SESSIONS[1], &[user_line("u3", "p2")]);
        let b1 = [user_line("u4", "p3"), assistant_line("u5", "u4", &long)];
        fixture.write(&fixture.root_b, "p3", SESSIONS[2], &b1);
        fixture
    }

    /// The project directory of `project` in `root`.
    fn project(root: &Path, project: &str) -> PathBuf {
        root.join("projects")
            .join(format!("-work-{CANARY}-{project}"))
    }

    fn write(&self, root: &Path, project: &str, session: &str, lines: &[String]) {
        let dir = Self::project(root, project);
        fs::create_dir_all(&dir).expect("a project directory");
        let text: String = lines.iter().map(|line| format!("{line}\n")).collect();
        fs::write(dir.join(format!("{session}.jsonl")), text).expect("a transcript");
    }

    /// The program in the scratch directory, with nothing in its environment but the
    /// home directory.
    fn program(&self) -> Command {
        program_in(Path::new(BIN), &self.home, &self.scratch.dir)
    }

    /// Runs `index --stats` with `data_dir` over `roots`.
    fn stats(&self, data_dir: &Path, roots: &[&Path]) -> Run {
        run(self.program().args(stats_args(data_dir, roots)))
    }

    /// Bytes of every transcript.
    fn transcript_bytes(&self) -> u64 {
        let a = [("p1", SESSIONS[0]), ("p2", SESSIONS[1])].map(|(p, s)| (&self.root_a, p, s));
        let b = [(&self.root_b, "p3", SESSIONS[2])];
        a.into_iter()
            .chain(b)
            .map(|(root, project, session)| {
                let path = Self::project(root, project).join(format!("{session}.jsonl"));
                fs::metadata(path).expect("a transcript").len()
            })
            .sum()
    }
}

/// Whether a file in `data` holds `text`.
fn data_holds(data: &Path, text: &str) -> bool {
    let entries = fs::read_dir(data).expect("the data directory");
    entries.flatten().any(|entry| {
        let mut bytes = Vec::new();
        fs::OpenOptions::new()
            .read(true)
            .open(entry.path())
            .and_then(|mut file| file.read_to_end(&mut bytes))
            .expect("a file of the data directory");
        bytes
            .windows(text.len())
            .any(|part| part == text.as_bytes())
    })
}

fn stats_args(data_dir: &Path, roots: &[&Path]) -> Vec<PathBuf> {
    let mut args: Vec<PathBuf> = ["index", "--stats", "--data-dir"].map(PathBuf::from).into();
    args.push(data_dir.to_path_buf());
    for root in roots {
        args.extend([PathBuf::from("--root"), root.to_path_buf()]);
    }
    args
}

#[cfg(unix)]
#[test]
fn two_roots_are_indexed_and_only_counts_are_printed() {
    let fixture = Fixture::new();
    let data = fixture.scratch.path("data");
    let ran = fixture.stats(&data, &[&fixture.root_a, &fixture.root_b]);
    assert_eq!((ran.code, ran.stderr.as_str()), (DONE, ""));
    let bytes = fixture.transcript_bytes();
    ran.expect_counts(&[
        ("roots_given", 2),
        ("roots_accepted", 2),
        ("progress_files_done", 3),
        ("progress_files_total", 3),
        ("progress_bytes_done", bytes),
        ("progress_bytes_total", bytes),
        ("files_read_to_end", 3),
        ("parsed_read", 5),
        ("messages_added", 5),
        ("blocks_added", 7),
        ("bytes_read", bytes),
        ("lines_read", 5),
        ("commits", 3),
        ("stored_roots", 2),
        ("stored_truncated_blocks", 3),
        ("stored_truncated_tool_inputs", 1),
    ]);
    assert!(data.join("index.db").is_file());
    assert!(
        !data.join("index.db-wal").exists(),
        "the log is copied back and removed"
    );
}

#[cfg(unix)]
#[test]
fn a_second_run_adds_nothing() {
    let fixture = Fixture::new();
    let data = fixture.scratch.path("data");
    let roots = [fixture.root_a.as_path(), fixture.root_b.as_path()];
    assert_eq!(fixture.stats(&data, &roots).code, DONE);
    let again = fixture.stats(&data, &roots);
    assert_eq!((again.code, again.stderr.as_str()), (DONE, ""));
    again.expect_counts(&[
        ("roots_given", 2),
        ("roots_accepted", 2),
        ("scan_unchanged", 3),
        ("stored_roots", 2),
        ("stored_truncated_blocks", 3),
        ("stored_truncated_tool_inputs", 1),
    ]);
}

#[cfg(unix)]
#[test]
fn refused_missing_repeated_and_relative_roots_are_counted() {
    let fixture = Fixture::new();
    // A link to a root kept below the folder of the SSH keys.
    let refused = fixture.home.join(".ssh").join("claude");
    fixture.write(&refused, "p9", SESSIONS[0], &[user_line("u9", "p9")]);
    let link = fixture.scratch.path("link");
    std::os::unix::fs::symlink(&refused, &link).expect("a link");
    let missing = fixture.scratch.path("missing");
    let relative = Path::new("roots/b");
    let data = fixture.scratch.path("data");
    let roots = [
        fixture.root_a.as_path(),
        &link,
        &missing,
        &fixture.root_a,
        relative,
    ];
    let ran = fixture.stats(&data, &roots);
    assert_eq!((ran.code, ran.stderr.as_str()), (DONE, ""));
    for (name, count) in [
        ("roots_given", 5),
        ("roots_accepted", 2),
        ("roots_missing", 1),
        ("roots_duplicate", 1),
        ("roots_denied", 1),
        ("roots_invalid", 0),
        ("roots_unavailable", 0),
        ("messages_added", 5),
        ("stored_roots", 2),
    ] {
        assert_eq!(ran.count(name), count, "{name}");
    }
}

/// Puts a transcript holding [`SECRET`] into a folder `secret` that a location of
/// `env` makes secret, and runs over root `a`, `secret` itself and a link to it from
/// outside, with a link to the transcript inside root `a`. Checks that both roots are
/// refused, that the link inside root `a` is not followed, and that the index holds
/// the text of root `a` but nothing of `secret`.
#[cfg(unix)]
fn expect_kept_out(fixture: &Fixture, secret: &Path, env: &[(&str, &Path)]) {
    use std::os::unix::fs::symlink;

    fixture.write(secret, "p9", SESSIONS[0], &[said("u9", "p9", SECRET)]);
    let transcript = Fixture::project(secret, "p9").join(format!("{}.jsonl", SESSIONS[0]));
    let inside = Fixture::project(&fixture.root_a, "p1").join(format!("{}.jsonl", LINKED));
    symlink(&transcript, inside).expect("a link to the transcript");
    let link = fixture.scratch.path("outside");
    symlink(secret, &link).expect("a link to the folder");
    let data = fixture.scratch.path("data");
    let mut program = fixture.program();
    for (name, value) in env {
        program.env(name, value);
    }
    let ran = run(program.args(stats_args(&data, &[&fixture.root_a, secret, &link])));
    assert_eq!((ran.code, ran.stderr.as_str()), (DONE, ""));
    for (name, count) in [
        ("roots_given", 3),
        ("roots_accepted", 1),
        ("roots_denied", 2),
        ("scan_links", 1),
        ("files_read_to_end", 2),
        ("messages_added", 3),
    ] {
        assert_eq!(ran.count(name), count, "{name}");
    }
    assert!(data_holds(&data, "says hello"), "the index holds root a");
    assert!(
        !data_holds(&data, SECRET),
        "the index holds nothing of the secret"
    );
}

#[cfg(unix)]
#[test]
fn the_home_variable_keeps_the_folders_of_keys_out() {
    let fixture = Fixture::new();
    let secret = fixture.home.join(".ssh").join("claude");
    expect_kept_out(&fixture, &secret, &[]);
}

#[cfg(unix)]
#[test]
fn the_configuration_variable_keeps_its_state_folders_out() {
    let fixture = Fixture::new();
    let config = fixture.scratch.path("config");
    let secret = config.join("shell-snapshots");
    expect_kept_out(&fixture, &secret, &[("CLAUDE_CONFIG_DIR", &config)]);
}

#[cfg(unix)]
#[test]
fn the_profile_variable_keeps_the_profile_folder_out() {
    let fixture = Fixture::new();
    let profiles = fixture.scratch.path("profiles");
    let secret = profiles.join("claude");
    expect_kept_out(&fixture, &secret, &[("ANTHROPIC_CONFIG_DIR", &profiles)]);
}

#[cfg(unix)]
#[test]
fn a_root_in_the_profile_directory_is_refused_and_none_accepted_exits_5() {
    let fixture = Fixture::new();
    let profiles = fixture.scratch.path("profiles");
    let root = profiles.join("claude");
    fixture.write(&root, "p9", SESSIONS[0], &[user_line("u9", "p9")]);
    let data = fixture.scratch.path("data");
    let ran = run(fixture
        .program()
        .env("ANTHROPIC_CONFIG_DIR", &profiles)
        .args(stats_args(&data, &[&root])));
    assert_eq!(ran.code, NO_ROOT_ACCEPTED);
    assert_eq!(
        ran.stderr,
        "aipdx-cli: roots.none_accepted: no transcript root was accepted\n"
    );
    ran.expect_counts(&[("roots_given", 1), ("roots_denied", 1)]);
}

#[cfg(unix)]
#[test]
fn a_missing_root_alone_prints_every_count_and_exits_5() {
    let fixture = Fixture::new();
    let data = fixture.scratch.path("data");
    let ran = fixture.stats(&data, &[&fixture.scratch.path("missing")]);
    assert_eq!(ran.code, NO_ROOT_ACCEPTED);
    assert_eq!(
        ran.stderr,
        "aipdx-cli: roots.none_accepted: no transcript root was accepted\n"
    );
    ran.expect_counts(&[("roots_given", 1), ("roots_missing", 1)]);
}

#[cfg(unix)]
#[test]
fn directories_that_cannot_be_listed_are_counted() {
    let fixture = Fixture::new();
    if !lock_out(&Fixture::project(&fixture.root_a, "p1"))
        || !lock_out(&fixture.root_b.join("projects"))
    {
        return;
    }
    let data = fixture.scratch.path("data");
    let ran = fixture.stats(&data, &[&fixture.root_a, &fixture.root_b]);
    assert_eq!((ran.code, ran.stderr.as_str()), (DONE, ""));
    for (name, count) in [
        ("roots_accepted", 2),
        ("scan_unlisted_transcript_dirs", 1),
        ("scan_unlisted_project_dirs", 1),
        ("files_read_to_end", 1),
        ("messages_added", 1),
    ] {
        assert_eq!(ran.count(name), count, "{name}");
    }
}

#[cfg(unix)]
#[test]
fn a_data_dir_inside_a_root_is_not_read() {
    let fixture = Fixture::new();
    let data = Fixture::project(&fixture.root_a, "p1");
    let first = fixture.stats(&data, &[&fixture.root_a]);
    assert_eq!((first.code, first.stderr.as_str()), (DONE, ""));
    // The lock file, the database, its log and its shared memory file.
    for (name, count) in [
        ("scan_other_files", 4),
        ("messages_added", 3),
        ("files_read_to_end", 2),
    ] {
        assert_eq!(first.count(name), count, "{name}");
    }
    let again = fixture.stats(&data, &[&fixture.root_a]);
    for (name, count) in [
        ("scan_unchanged", 2),
        ("messages_added", 0),
        ("files_refused", 0),
    ] {
        assert_eq!(again.count(name), count, "{name}");
    }
}

#[cfg(unix)]
#[test]
fn a_data_dir_reached_through_a_link_is_not_read() {
    let fixture = Fixture::new();
    let link = fixture.scratch.path("data");
    let real = Fixture::project(&fixture.root_a, "p1");
    std::os::unix::fs::symlink(&real, &link).expect("a link");
    let ran = fixture.stats(&link, &[&fixture.root_a]);
    assert_eq!((ran.code, ran.stderr.as_str()), (DONE, ""));
    for (name, count) in [("scan_other_files", 4), ("messages_added", 3)] {
        assert_eq!(ran.count(name), count, "{name}");
    }
    assert!(real.join("index.db").is_file());
}

#[cfg(unix)]
#[test]
fn a_missing_data_dir_is_created_also_when_relative_and_an_existing_one_keeps_its_files() {
    let fixture = Fixture::new();
    let created = fixture.scratch.path("new/deeper/data");
    assert_eq!(fixture.stats(&created, &[&fixture.root_a]).code, DONE);
    assert!(created.join("index.db").is_file());
    // A relative root shows first that the program runs in the scratch directory, so a
    // run in any other directory stops the test before a relative data directory is
    // created there.
    let probe = fixture.stats(&fixture.scratch.path("probe"), &[Path::new("roots/a")]);
    assert_eq!((probe.code, probe.count("roots_accepted")), (DONE, 1));
    let relative = Path::new("relative/data");
    assert_eq!(fixture.stats(relative, &[&fixture.root_a]).code, DONE);
    let from_the_working_dir = fixture.scratch.path("relative/data/index.db");
    assert!(from_the_working_dir.is_file());
    let existing = fixture.scratch.path("existing");
    fs::create_dir_all(&existing).expect("a directory");
    fs::write(existing.join("keep.txt"), "kept").expect("a file");
    let ran = fixture.stats(&existing, &[&fixture.root_a]);
    assert_eq!((ran.code, ran.count("messages_added")), (DONE, 3));
    assert_eq!(
        fs::read_to_string(existing.join("keep.txt")).expect("kept"),
        "kept"
    );
}

#[cfg(unix)]
#[test]
fn a_data_dir_that_cannot_be_created_fails_with_4() {
    let fixture = Fixture::new();
    let parent = fixture.scratch.path("closed");
    fs::create_dir_all(&parent).expect("a directory");
    if !lock_out(&parent) {
        return;
    }
    let ran = fixture.stats(&parent.join("data"), &[&fixture.root_a]);
    ran.expect_failure(
        INDEX_FAILED,
        "index.unusable: the index database cannot be used",
    );
}

#[cfg(unix)]
#[test]
fn a_data_dir_that_is_a_file_fails_with_4() {
    let fixture = Fixture::new();
    let file = fixture.scratch.path("file");
    fs::write(&file, CANARY).expect("a file");
    let ran = fixture.stats(&file, &[&fixture.root_a]);
    ran.expect_failure(
        INDEX_FAILED,
        "index.unusable: the index database cannot be used",
    );
}

#[cfg(unix)]
#[test]
fn a_damaged_database_fails_with_4() {
    let fixture = Fixture::new();
    let data = fixture.scratch.path("data");
    fs::create_dir_all(&data).expect("a data directory");
    fs::write(data.join("index.db"), CANARY.repeat(1000)).expect("a damaged database");
    let ran = fixture.stats(&data, &[&fixture.root_a]);
    ran.expect_failure(INDEX_FAILED, "index.corrupt: the index database is damaged");
}

#[cfg(unix)]
#[test]
fn an_index_that_another_program_writes_fails_with_4() {
    let fixture = Fixture::new();
    let data = fixture.scratch.path("data");
    assert_eq!(fixture.stats(&data, &[&fixture.root_a]).code, DONE);
    let lock = fs::OpenOptions::new()
        .write(true)
        .open(data.join("aipdx.lock"))
        .expect("the lock file");
    lock.try_lock().expect("the lock");
    let ran = fixture.stats(&data, &[&fixture.root_a]);
    ran.expect_failure(
        INDEX_FAILED,
        "index.locked: another program writes the index in this data directory",
    );
}

/// A writer lock held while the database does not exist yet, or is still empty, is
/// what a run meets while another run creates the index in the same data directory:
/// it exits 4 with `index.locked` and creates no database file.
#[cfg(unix)]
#[test]
fn a_lock_held_before_the_database_is_set_up_fails_with_4() {
    let fixture = Fixture::new();
    for empty_database in [false, true] {
        let data = fixture
            .scratch
            .path(if empty_database { "empty" } else { "none" });
        fs::create_dir_all(&data).expect("a data directory");
        if empty_database {
            fs::write(data.join("index.db"), "").expect("an empty database");
        }
        let lock = fs::File::create(data.join("aipdx.lock")).expect("the lock file");
        lock.try_lock().expect("the lock");
        let ran = fixture.stats(&data, &[&fixture.root_a]);
        ran.expect_failure(
            INDEX_FAILED,
            "index.locked: another program writes the index in this data directory",
        );
        assert_eq!(data.join("index.db").is_file(), empty_database);
    }
}

/// Every way the home directory, the profile directory or the data directory cannot
/// be set up exits 3 before the data directory is touched: a missing one is not
/// created, an existing one keeps its files and its mode.
#[cfg(unix)]
#[test]
fn a_setup_failure_exits_3_and_leaves_the_data_dir_untouched() {
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt;

    let fixture = Fixture::new();
    let existing = fixture.scratch.path("existing");
    fs::create_dir_all(&existing).expect("a data directory");
    fs::write(existing.join("keep.txt"), "kept").expect("a file");
    set_mode(&existing, OPEN_MODE);
    let unset = "home.missing: the home directory is not set";
    let setup = "index.setup_failed: the transcript folders could not be prepared for reading";
    let environments: [(&str, Option<&str>, &str); 5] = [
        (HOME_VAR, None, unset),
        (HOME_VAR, Some(""), unset),
        (HOME_VAR, Some("home"), setup),
        (HOME_VAR, Some("/"), setup),
        ("ANTHROPIC_CONFIG_DIR", Some("profiles"), setup),
    ];
    for (name, value, line) in environments {
        for data in [fixture.scratch.path("data"), existing.clone()] {
            let mut program = fixture.program();
            match value {
                Some(value) => program.env(name, value),
                None => program.env_remove(name),
            };
            let ran = run(program.args(stats_args(&data, &[&fixture.root_a])));
            ran.expect_failure(SETUP_FAILED, line);
        }
        expect_untouched(&fixture.scratch.path("data"), &existing);
    }
    let dotted = fixture.scratch.path("existing/../data");
    let not_utf8 = fixture.scratch.dir.join(OsStr::from_bytes(b"data-\xff"));
    for data in [dotted, not_utf8] {
        fixture
            .stats(&data, &[&fixture.root_a])
            .expect_failure(SETUP_FAILED, setup);
        assert!(!data.exists());
        expect_untouched(&fixture.scratch.path("data"), &existing);
    }
}

/// Checks that `missing` was not created and that `existing` holds its one file and
/// keeps its mode.
#[cfg(unix)]
fn expect_untouched(missing: &Path, existing: &Path) {
    use std::os::unix::fs::PermissionsExt;

    assert!(!missing.exists(), "no data directory is created");
    let names: Vec<_> = fs::read_dir(existing)
        .expect("the data directory")
        .flatten()
        .map(|entry| entry.file_name())
        .collect();
    assert_eq!(names, ["keep.txt"]);
    let mode = fs::metadata(existing)
        .expect("the data directory")
        .permissions()
        .mode();
    assert_eq!(mode & MODE_BITS, OPEN_MODE);
}

/// Transcripts, and characters in each, of a root too large for [`FILE_LIMIT`].
#[cfg(target_os = "linux")]
const BIG_SESSIONS: u64 = 20;
#[cfg(target_os = "linux")]
const BIG_TEXT: usize = 60_000;
/// A file size limit, in the blocks of 512 bytes of the shell: room for a new index,
/// not for a few of the large transcripts.
#[cfg(target_os = "linux")]
const FILE_LIMIT: u32 = 2048;
/// The lines of the roots and of the progress.
#[cfg(target_os = "linux")]
const PASS_LINES: usize = 12;

/// A database that fails in the middle of the pass, as a write meets the file size
/// limit, exits 4 after the lines of the roots and of the last progress.
#[cfg(target_os = "linux")]
#[test]
fn a_database_failure_in_the_middle_of_the_pass_prints_how_far_it_got() {
    let fixture = Fixture::new();
    let root = fixture.scratch.path("roots/big");
    let text = format!("{CANARY}{}", "z".repeat(BIG_TEXT));
    for n in 0..BIG_SESSIONS {
        let line = said(&format!("u{n}"), "p7", &text);
        fixture.write(
            &root,
            "p7",
            &format!("00000000-0000-4000-8000-{n:012}"),
            &[line],
        );
    }
    let data = fixture.scratch.path("data");
    // The signal of the limit is ignored, so the write fails instead of the program.
    let script = format!("trap '' XFSZ; ulimit -f {FILE_LIMIT}; exec \"$0\" \"$@\"");
    let ran = run(
        program_in(Path::new("/bin/sh"), &fixture.home, &fixture.scratch.dir)
            .arg("-c")
            .arg(script)
            .arg(BIN)
            .args(stats_args(&data, &[&root])),
    );
    assert_eq!(
        (ran.code, ran.stderr.as_str()),
        (
            INDEX_FAILED,
            "aipdx-cli: index.failed: the index database could not be read or written\n"
        )
    );
    let counts = ran.counts();
    let names: Vec<&str> = counts.iter().map(|(name, _)| name.as_str()).collect();
    assert_eq!(names, NAMES[..PASS_LINES]);
    let (done, total) = (
        ran.count("progress_files_done"),
        ran.count("progress_files_total"),
    );
    assert_eq!((ran.count("roots_accepted"), total), (1, BIG_SESSIONS));
    assert!(done > 0 && done < total, "{done}");
}

/// The full device, on which every write fails.
#[cfg(target_os = "linux")]
fn full_device() -> fs::File {
    fs::OpenOptions::new()
        .write(true)
        .open("/dev/full")
        .expect("the full device")
}

/// Counts that cannot be written exit 1, also when no root was accepted, and the line
/// of that failure follows; a failure with nothing to print keeps its own status.
#[cfg(target_os = "linux")]
#[test]
fn counts_that_cannot_be_written_exit_1_whatever_else_failed() {
    let fixture = Fixture::new();
    let data = fixture.scratch.path("data");
    let full = |args: Vec<PathBuf>| run(fixture.program().stdout(full_device()).args(args));
    let done = full(stats_args(&data, &[&fixture.root_a]));
    assert_eq!(
        (done.code, done.stderr.as_str()),
        (OUTPUT_FAILED, OUTPUT_FAILED_LINE)
    );
    let none = full(stats_args(&data, &[&fixture.scratch.path("missing")]));
    assert_eq!(none.code, OUTPUT_FAILED);
    assert_eq!(
        none.stderr,
        format!(
            "{OUTPUT_FAILED_LINE}aipdx-cli: roots.none_accepted: no transcript root was accepted\n"
        )
    );
    let help = full(vec![PathBuf::from("--help")]);
    assert_eq!(
        (help.code, help.stderr.as_str()),
        (OUTPUT_FAILED, OUTPUT_FAILED_LINE)
    );
    let args = stats_args(&data, &[&fixture.root_a]);
    let unset = run(fixture
        .program()
        .env_remove(HOME_VAR)
        .stdout(full_device())
        .args(args));
    unset.expect_failure(SETUP_FAILED, "home.missing: the home directory is not set");
}

/// A Rust program ignores the signal of a pipe without a reader, so the write fails
/// and the program exits 1 with its line, without a panic.
#[cfg(unix)]
#[test]
fn a_pipe_without_a_reader_exits_1_without_a_panic() {
    let fixture = Fixture::new();
    let data = fixture.scratch.path("data");
    let (reader, writer) = std::io::pipe().expect("a pipe");
    drop(reader);
    let ran = run(fixture
        .program()
        .stdout(writer)
        .args(stats_args(&data, &[&fixture.root_a])));
    assert_eq!(
        (ran.code, ran.stderr.as_str()),
        (OUTPUT_FAILED, OUTPUT_FAILED_LINE)
    );
}

/// The program with the arguments, in an empty scratch directory that is also its
/// home directory; checks that the run left the directory empty.
fn bare(args: &[&str]) -> Run {
    let scratch = Scratch::new();
    let ran = run(program_in(Path::new(BIN), &scratch.dir, &scratch.dir).args(args));
    let left = fs::read_dir(&scratch.dir)
        .expect("the scratch directory")
        .count();
    assert_eq!(left, 0, "{args:?}");
    ran
}

/// The forms in which the code of this file may name the type that starts programs,
/// as the text before and after the name: its one import, the type that a builder
/// returns, the type that [`run`] takes and the one call that makes one. An import
/// under another name, a type alias or a constructor reached any other way fails.
const COMMAND_FORMS: [(&str, &str); 4] = [
    ("use std::process::", ";"),
    ("-> ", " {"),
    ("&mut ", ")"),
    ("", "::new("),
];
/// What may follow the name of the process module in the code of this file: the
/// import of the type and the id of this process. A renamed module or a group
/// import fails.
const PROCESS_FORMS: [&str; 2] = ["::Command;", "::id()"];

/// Every program a test runs is started by [`program_in`], and that clears the
/// environment and sets the home and working directories. The source is read without
/// its comments and literals, so a call left in a comment does not count.
#[test]
fn every_run_starts_through_the_one_builder() {
    let code = code_only(include_str!("index_stats.rs"));
    let command = "Command";
    assert_eq!(
        code.matches("Command::new(").count(),
        1,
        "one place starts programs"
    );
    for at in places_of(&code, command) {
        let (before, after) = (&code[..at], &code[at + command.len()..]);
        let known = COMMAND_FORMS
            .iter()
            .any(|(head, tail)| before.ends_with(head) && after.starts_with(tail));
        assert!(known, "{}", line_at(&code, at));
    }
    let module = "process";
    for at in places_of(&code, module) {
        let after = &code[at + module.len()..];
        let known = PROCESS_FORMS.iter().any(|form| after.starts_with(form));
        assert!(known, "{}", line_at(&code, at));
    }
    let builder = code.split_once("fn program_in(").expect("the builder").1;
    let body = &builder[..builder.find("\n}\n").expect("its end")];
    for call in [
        "Command::new(",
        ".env_clear()",
        ".env(HOME_VAR, home)",
        ".current_dir(dir)",
    ] {
        assert!(body.contains(call), "{call}");
    }
}

/// The comments and literals that the scan removes are gone, the code around them
/// stays, and a lifetime is not taken for a character literal.
#[test]
fn the_scan_of_the_source_keeps_code_only() {
    let source = concat!(
        "a // b.env_clear()\n",
        "c /* d /* e */ f */ g\n",
        "h \"i \\\" // j\" k 'l' '\\'' '\"' m\n",
        "n r#\"o \" p\"# b\"q\" br\"s\" t\n",
        "fn u<'v>(w: &'v X) {}\n",
    );
    assert_eq!(
        code_only(source),
        concat!(
            "a \n",
            "c   g\n",
            "h \"\" k '' '' '' m\n",
            "n \"\" b\"\" b\"\" t\n",
            "fn u<'v>(w: &'v X) {}\n",
        )
    );
}

/// The code of `source`: its comments removed, each block comment left as one space,
/// and its string and character literals emptied, so that a search meets code only.
fn code_only(source: &str) -> String {
    let chars: Vec<char> = source.chars().collect();
    let mut code = String::with_capacity(source.len());
    let mut at = 0;
    while let Some(&c) = chars.get(at) {
        let next = chars.get(at + 1).copied();
        let literal = match (c, next) {
            ('/', Some('/')) => {
                at = line_end(&chars, at);
                continue;
            }
            ('/', Some('*')) => {
                code.push(' ');
                at = block_comment_end(&chars, at);
                continue;
            }
            ('"', _) => Some(("\"\"", quoted_end(&chars, at + 1, '"'))),
            ('\'', _) => char_literal_end(&chars, at).map(|end| ("''", end)),
            ('r', _) if may_start_raw_string(&chars, at) => {
                raw_string_end(&chars, at).map(|end| ("\"\"", end))
            }
            _ => None,
        };
        match literal {
            Some((empty, end)) => {
                code.push_str(empty);
                at = end;
            }
            None => {
                code.push(c);
                at += 1;
            }
        }
    }
    code
}

fn is_name_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// Whether the `r` at `at` can open a raw string: no name goes on before it, but the
/// `b` of a raw byte string may.
fn may_start_raw_string(chars: &[char], at: usize) -> bool {
    match at.checked_sub(1).map(|before| chars[before]) {
        Some(before) => !is_name_char(before) || before == 'b',
        None => true,
    }
}

/// Where the line comment at `start` ends: at its newline, which stays.
fn line_end(chars: &[char], start: usize) -> usize {
    chars[start..]
        .iter()
        .position(|&c| c == '\n')
        .map_or(chars.len(), |n| start + n)
}

/// Where the block comment at `start` ends, after the comments nested in it.
fn block_comment_end(chars: &[char], start: usize) -> usize {
    let mut depth = 0_usize;
    let mut at = start;
    while at < chars.len() {
        match (chars[at], chars.get(at + 1)) {
            ('/', Some('*')) => {
                depth += 1;
                at += 2;
            }
            ('*', Some('/')) => {
                depth -= 1;
                at += 2;
                if depth == 0 {
                    return at;
                }
            }
            _ => at += 1,
        }
    }
    chars.len()
}

/// Where a literal that opened before `from` ends: after the first `quote` that no
/// backslash escapes.
fn quoted_end(chars: &[char], from: usize, quote: char) -> usize {
    let mut at = from;
    while let Some(&c) = chars.get(at) {
        match c {
            '\\' => at += 2,
            _ if c == quote => return at + 1,
            _ => at += 1,
        }
    }
    chars.len()
}

/// Where the character literal at `start` ends; `None` for a lifetime or a label.
fn char_literal_end(chars: &[char], start: usize) -> Option<usize> {
    match (chars.get(start + 1), chars.get(start + 2)) {
        (Some('\\'), _) => Some(quoted_end(chars, start + 1, '\'')),
        (Some(_), Some('\'')) => Some(start + 3),
        _ => None,
    }
}

/// Where the raw string that starts with the `r` at `start` ends; `None` when the `r`
/// starts no raw string.
fn raw_string_end(chars: &[char], start: usize) -> Option<usize> {
    let hashes = chars[start + 1..].iter().take_while(|&&c| c == '#').count();
    let open = start + 1 + hashes;
    if chars.get(open) != Some(&'"') {
        return None;
    }
    let closes =
        |at: &usize| chars[*at] == '"' && (1..=hashes).all(|n| chars.get(at + n) == Some(&'#'));
    (open + 1..chars.len())
        .find(closes)
        .map(|at| at + 1 + hashes)
}

/// The places of `name` in `code` where it stands as a whole name.
fn places_of<'a>(code: &'a str, name: &'a str) -> impl Iterator<Item = usize> + 'a {
    code.match_indices(name)
        .map(|(at, _)| at)
        .filter(move |&at| {
            !code[..at].ends_with(is_name_char)
                && !code[at + name.len()..].starts_with(is_name_char)
        })
}

/// The line of `code` around `at`.
fn line_at(code: &str, at: usize) -> &str {
    let start = code[..at].rfind('\n').map_or(0, |n| n + 1);
    let end = code[at..].find('\n').map_or(code.len(), |n| at + n);
    &code[start..end]
}

/// Set for a run of this test program that [`a_program_sees_nothing_of_the_test_environment`]
/// starts: the root and the data directory of the program that the run starts.
#[cfg(unix)]
const INSIDE_ROOT_VAR: &str = "AIPDX_CLI_TEST_ROOT";
#[cfg(unix)]
const INSIDE_DATA_VAR: &str = "AIPDX_CLI_TEST_DATA";
/// The test that such a run runs.
#[cfg(unix)]
const INSIDE_TEST: &str = "inside_a_test_run_that_has_the_configuration_variable";
/// The variable that makes the state folders of a directory secret.
#[cfg(unix)]
const CLAUDE_CONFIG_VAR: &str = "CLAUDE_CONFIG_DIR";

/// The builder keeps the environment of the tests from the programs it starts. This
/// test program is started again through the builder with `CLAUDE_CONFIG_DIR` set,
/// and its one test there runs the program over a state folder of that directory: a
/// variable that went through would make the folder secret and refuse the root.
#[cfg(unix)]
#[test]
fn a_program_sees_nothing_of_the_test_environment() {
    let fixture = Fixture::new();
    let config = fixture.scratch.path("config");
    let root = config.join("shell-snapshots");
    fixture.write(&root, "p9", SESSIONS[0], &[user_line("u9", "p9")]);
    let tests = env::current_exe().expect("this test program");
    let ran = run(program_in(&tests, &fixture.home, &fixture.scratch.dir)
        .env(CLAUDE_CONFIG_VAR, &config)
        .env(INSIDE_ROOT_VAR, &root)
        .env(INSIDE_DATA_VAR, fixture.scratch.path("data"))
        .args(["--exact", INSIDE_TEST, "--ignored"]));
    assert_eq!(ran.code, DONE, "{}", ran.stdout);
    assert!(ran.stdout.contains(" 1 passed;"), "{}", ran.stdout);
}

/// Run only by [`a_program_sees_nothing_of_the_test_environment`]; elsewhere, without
/// its variables, it does nothing.
#[cfg(unix)]
#[test]
#[ignore = "started by a_program_sees_nothing_of_the_test_environment"]
fn inside_a_test_run_that_has_the_configuration_variable() {
    let (Some(root), Some(data), Some(home)) = (
        env::var_os(INSIDE_ROOT_VAR),
        env::var_os(INSIDE_DATA_VAR),
        env::var_os(HOME_VAR),
    ) else {
        return;
    };
    assert!(
        env::var_os(CLAUDE_CONFIG_VAR).is_some(),
        "the variable is set"
    );
    let dir = env::current_dir().expect("the working directory");
    let args = stats_args(Path::new(&data), &[Path::new(&root)]);
    let ran = run(program_in(Path::new(BIN), Path::new(&home), &dir).args(args));
    assert_eq!((ran.code, ran.stderr.as_str()), (DONE, ""));
    for (name, count) in [
        ("roots_accepted", 1),
        ("roots_denied", 0),
        ("messages_added", 1),
    ] {
        assert_eq!(ran.count(name), count, "{name}");
    }
}

#[test]
fn usage_errors_exit_2_with_a_fixed_text_on_stderr_only() {
    let help = bare(&["--help"]);
    assert_eq!((help.code, help.stderr.as_str()), (DONE, ""));
    let cases: [(&[&str], &str); 7] = [
        (
            &["index", "--stats", "--root", "canary-root"],
            "index needs --data-dir",
        ),
        (
            &["index", "--stats", "--data-dir", "canary-data"],
            "index needs at least one --root",
        ),
        (
            &[
                "index",
                "--data-dir",
                "canary-data",
                "--root",
                "canary-root",
            ],
            "index needs --stats",
        ),
        (&["index", "--stats", "--canary"], "unknown option"),
        (&["canary"], "unknown command"),
        (
            &["index", "--stats", "--data-dir"],
            "an option is missing its value",
        ),
        (
            &[
                "index",
                "--stats",
                "--data-dir",
                "canary-a",
                "--data-dir",
                "canary-b",
                "--root",
                "r",
            ],
            "an option that may be given once is repeated",
        ),
    ];
    for (args, message) in cases {
        let ran = bare(args);
        assert_eq!((ran.code, ran.stdout.as_str()), (USAGE, ""), "{args:?}");
        assert_eq!(
            ran.stderr,
            format!("aipdx-cli: usage: {message}\n{}", help.stdout)
        );
    }
}

#[test]
fn help_goes_to_stdout_and_no_argument_prints_the_version() {
    for flag in ["--help", "-h"] {
        let help = bare(&[flag]);
        assert_eq!((help.code, help.stderr.as_str()), (DONE, ""));
        assert!(
            help.stdout
                .starts_with("usage: aipdx-cli index --stats --data-dir <dir>")
        );
    }
    let version = bare(&[]);
    assert_eq!((version.code, version.stderr.as_str()), (DONE, ""));
    assert_eq!(
        version.stdout,
        format!("aipdx-cli {}\n", env!("CARGO_PKG_VERSION"))
    );
}

#[cfg(windows)]
#[test]
fn roots_are_out_of_reach_on_windows() {
    let fixture = Fixture::new();
    let data = fixture.scratch.path("data");
    let ran = run(fixture
        .program()
        .args(stats_args(&data, &[&fixture.root_a, &fixture.root_b])));
    assert_eq!(ran.code, NO_ROOT_ACCEPTED);
    ran.expect_counts(&[("roots_given", 2), ("roots_unavailable", 2)]);
}
