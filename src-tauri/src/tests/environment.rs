//! The launch inputs as the environment of the process gives them, and the launch
//! that reads them. The variables are not set in this process: a copy of the test
//! binary is started with them, and the copy reads them or launches the indexing.

use std::ffi::OsString;
use std::io::Read;
use std::path::Path;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use aipdx_core::dto::status::{IndexPhase, IndexStatus};
use tauri::test::mock_builder;
use tauri::{Manager, Runtime};

use super::INDEXING_LIMIT;
use crate::configure;
use crate::indexer;
use crate::state::AppState;

/// Set in the copies of the test binary; its value names what the copy was given.
const COPY_VAR: &str = "AIPDX_TEST_LAUNCH_ENVIRONMENT";
/// The value of [`COPY_VAR`] for a copy given the three variables.
const SET: &str = "set";
/// The value of [`COPY_VAR`] for a copy given none of them.
const UNSET: &str = "unset";
/// The full name of the test, as the test binary filters it.
const TEST_NAME: &str =
    "tests::environment::the_launch_reads_its_variables_from_the_environment_of_the_process";
/// The values of [`COPY_VAR`] for a copy that launches the indexing over a home with
/// one transcript, with `AIPDX_DEV_INDEX` set to [`DEV_INDEX`] or unset.
const LAUNCH_WITH_VARIABLE: &str = "launch-with-variable";
const LAUNCH_WITHOUT_VARIABLE: &str = "launch-without-variable";
/// The full name of the launch test, as the test binary filters it.
const LAUNCH_TEST_NAME: &str = "tests::environment::a_launch_takes_the_kind_of_the_running_build";
/// The values given to the copy that gets the variables.
const DEV_INDEX: &str = "1";
const CONFIG_DIR: &str = "/elsewhere/claude";
const PROFILE_DIR: &str = "/elsewhere/anthropic";
/// How long a copy may run.
const COPY_LIMIT: Duration = Duration::from_secs(60);
/// How often a copy is checked for its end.
const POLL: Duration = Duration::from_millis(20);

#[test]
fn the_launch_reads_its_variables_from_the_environment_of_the_process() {
    match std::env::var(COPY_VAR).as_deref() {
        Ok(SET) => return read_in_the_copy(true),
        Ok(UNSET) => return read_in_the_copy(false),
        _ => {}
    }
    for given in [SET, UNSET] {
        let home = tempfile::tempdir().expect("a temporary home");
        let mut copy = start_copy(given, home.path());
        let status = wait(&mut copy);
        let output = output_of(&mut copy);
        assert!(status.success(), "the copy given {given} failed:\n{output}");
        assert!(output.contains("1 passed"), "{output}");
    }
}

/// The launch itself, as the setup of the application calls it, in a test binary with a
/// clean environment and a temporary home that holds one transcript: it indexes the
/// home with `AIPDX_DEV_INDEX` set to `1`, and without it only in a release build. The
/// kind expected is worked out here from how this binary was compiled, not asked of the
/// code under test: a test binary compiled with debug assertions, or one that loads the
/// development server, as every test binary does unless it bundles its frontend, is a
/// development build.
#[test]
fn a_launch_takes_the_kind_of_the_running_build() {
    match std::env::var(COPY_VAR).as_deref() {
        Ok(LAUNCH_WITH_VARIABLE) => return launch_in_the_copy(true),
        Ok(LAUNCH_WITHOUT_VARIABLE) => return launch_in_the_copy(false),
        _ => {}
    }
    for given in [LAUNCH_WITH_VARIABLE, LAUNCH_WITHOUT_VARIABLE] {
        let home = tempfile::tempdir().expect("a temporary home");
        let project = home.path().join(".claude").join("projects").join("-w");
        std::fs::create_dir_all(&project).expect("a project directory");
        let line = "{\"type\":\"user\",\"cwd\":\"/w\",\"timestamp\":\"2026-01-02T03:04:05Z\",\
                    \"message\":{\"content\":\"hello\"}}\n";
        let transcript = project.join("00000000-0000-4000-8000-000000000001.jsonl");
        std::fs::write(transcript, line).expect("a transcript");
        let mut command = copy_command(LAUNCH_TEST_NAME, given, home.path());
        if given == LAUNCH_WITH_VARIABLE {
            command.env("AIPDX_DEV_INDEX", DEV_INDEX);
        }
        let mut copy = command.spawn().expect("the copy starts");
        let status = wait(&mut copy);
        let output = output_of(&mut copy);
        assert!(status.success(), "the copy given {given} failed:\n{output}");
        assert!(output.contains("1 passed"), "{output}");
    }
}

/// In the copy: the launch indexes the one transcript of the home when `given` or in a
/// release build, and opens the index without any root otherwise.
fn launch_in_the_copy(given: bool) {
    let development = cfg!(debug_assertions) || tauri::is_dev();
    let indexes = given || !development;
    let app = configure(mock_builder())
        .build(tauri::generate_context!(test = true))
        .expect("the application builds");
    indexer::launch(app.handle());
    let status = settled_status(app.handle());
    assert_eq!(status.phase, IndexPhase::Ready);
    assert_eq!(status.roots.len(), usize::from(indexes), "{status:?}");
    assert_eq!(status.files_done, u64::from(indexes), "{status:?}");
}

/// The status of the index once the indexing is ready or failed.
fn settled_status<R: Runtime>(app: &tauri::AppHandle<R>) -> IndexStatus {
    let deadline = Instant::now() + INDEXING_LIMIT;
    loop {
        let status = app.state::<AppState>().index().status();
        if matches!(status.phase, IndexPhase::Ready | IndexPhase::Failed) {
            return status;
        }
        assert!(
            Instant::now() < deadline,
            "the indexing did not end in time"
        );
        thread::sleep(POLL);
    }
}

/// In the copy: the inputs read through the path resolver and the environment hold the
/// three variables when `given`, none of them otherwise, and the temporary home.
fn read_in_the_copy(given: bool) {
    let app = configure(mock_builder())
        .build(tauri::generate_context!(test = true))
        .expect("the application builds");
    let inputs = indexer::read_inputs(app.handle());
    let value = |value: &str| given.then(|| OsString::from(value));
    assert_eq!(inputs.dev_index, value(DEV_INDEX));
    assert_eq!(inputs.claude_config_dir, value(CONFIG_DIR));
    assert_eq!(inputs.anthropic_config_dir, value(PROFILE_DIR));
    let home = std::env::var_os("HOME").expect("the copy has a home");
    assert_eq!(inputs.home.as_deref(), Some(Path::new(&home)));
    let data_dir = inputs.data_dir.expect("a data directory");
    assert!(
        data_dir.starts_with(&home),
        "the data directory is in the home"
    );
}

/// Starts a copy of the test binary with a clean environment in `home`, given the
/// three variables when `given` is [`SET`].
fn start_copy(given: &str, home: &Path) -> Child {
    let mut command = copy_command(TEST_NAME, given, home);
    if given == SET {
        command
            .env("AIPDX_DEV_INDEX", DEV_INDEX)
            .env("CLAUDE_CONFIG_DIR", CONFIG_DIR)
            .env("ANTHROPIC_CONFIG_DIR", PROFILE_DIR);
    }
    command.spawn().expect("the copy starts")
}

/// A copy of the test binary that runs the test `test` alone, with a clean environment
/// in `home` and [`COPY_VAR`] set to `given`.
fn copy_command(test: &str, given: &str, home: &Path) -> Command {
    let mut command = Command::new(std::env::current_exe().expect("the test binary"));
    command
        .args([test, "--exact", "--test-threads=1"])
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("HOME", home)
        .env(COPY_VAR, given)
        .current_dir(home)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    command
}

/// Waits for `child` to end, and ends it when it runs past the limit.
pub(super) fn wait(child: &mut Child) -> ExitStatus {
    let deadline = Instant::now() + COPY_LIMIT;
    loop {
        if let Some(status) = child.try_wait().expect("the copy can be waited for") {
            return status;
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            panic!("the copy of the test binary did not end in time");
        }
        thread::sleep(POLL);
    }
}

/// Everything `child` wrote, standard output and standard error.
pub(super) fn output_of(child: &mut Child) -> String {
    let mut output = String::new();
    let pipes: [Option<Box<dyn Read>>; 2] = [
        child
            .stdout
            .take()
            .map(|out| Box::new(out) as Box<dyn Read>),
        child
            .stderr
            .take()
            .map(|err| Box::new(err) as Box<dyn Read>),
    ];
    for pipe in pipes {
        let mut bytes = Vec::new();
        pipe.expect("piped")
            .read_to_end(&mut bytes)
            .expect("readable");
        output.push_str(&String::from_utf8_lossy(&bytes));
    }
    output
}
