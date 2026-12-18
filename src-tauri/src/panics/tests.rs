use std::io::Read;
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use super::{OWN_SOURCE_ROOTS, PanicLine, install_report, is_own_source};

/// The workspace manifest, which lists the members whose files are this repository's.
const WORKSPACE_MANIFEST: &str = include_str!("../../../Cargo.toml");
/// The line that a panic writes, spelt out here so that a change of it shows.
const EXPECTED_LINE: &str = "aipdx hit an internal error";
/// Set for the copy of the test binary that panics; the test that sees it panics a
/// thread under the hook instead of starting the copy.
const CHILD_VAR: &str = "AIPDX_PANIC_HOOK_CHILD";
/// A message that must not reach the output.
const CANARY: &str = "canary-3d1f0b panic text from a transcript";
/// The full name of the test, as the test binary filters it.
const TEST_NAME: &str = "panics::tests::a_panic_in_this_repository_writes_the_line_and_its_place";
/// Where this file is, as the panic location names it.
const THIS_FILE: &str = "src-tauri/src/panics/tests.rs";
/// How long the copy of the test binary may run.
const CHILD_LIMIT: Duration = Duration::from_secs(60);
/// How often the copy is checked for its end.
const POLL: Duration = Duration::from_millis(20);

/// The line for a panic at `file` and `line`.
fn line_for(file: &str, line: u32) -> String {
    PanicLine::new(Some((file, line))).to_string()
}

#[test]
fn a_place_in_this_repository_is_written_with_its_line_and_no_column() {
    let own = [
        ("src-tauri/src/lib.rs", 12),
        ("crates/aipdx-core/src/index/write/pass.rs", 1),
        ("crates/aipdx-cli/src/main.rs", 7),
        ("src-tauri/src/a-b_c.d.rs", 0),
        ("src-tauri/src/lib.rs", u32::MAX),
    ];
    for (file, line) in own {
        assert_eq!(
            line_for(file, line),
            format!("{EXPECTED_LINE} at {file}:{line}")
        );
    }
    let long = format!("crates/aipdx-core/src/{}.rs", "a/".repeat(2000));
    assert_eq!(line_for(&long, 3), format!("{EXPECTED_LINE} at {long}:3"));
}

#[test]
fn any_other_place_is_left_out() {
    let foreign = [
        "/home/someone/.cargo/registry/src/index.crates.io-0/tao-0.38.0/src/lib.rs",
        "/rustc/0123456789abcdef/library/core/src/option.rs",
        "/home/someone/aipdx/src-tauri/src/lib.rs",
        "src-tauri/../../etc/lib.rs",
        "src-tauri/src/../../../outside.rs",
        "crates/aipdx-core/..",
        "",
        "src-tauri",
        "src-tauri-other/src/lib.rs",
        "crates/aipdx-core-extra/src/lib.rs",
        "crates/other/src/lib.rs",
        "vendor/src-tauri/src/lib.rs",
        "./src-tauri/src/lib.rs",
        "src-tauri\\src\\lib.rs",
        "src-tauri/src\\x.rs",
        "crates/aipdx-core/src\\..\\x.rs",
        "src-tauri/x\\..\\..\\y.rs",
        "C:\\Users\\someone\\aipdx\\src-tauri\\src\\lib.rs",
        "C:/Users/someone/aipdx/src-tauri/src/lib.rs",
        "src-tauri/src/lib.rs\nsecond line",
        "src-tauri/src/a b.rs",
        "src-tauri/src/\u{e9}.rs",
    ];
    for file in foreign {
        for line in [0, 1, u32::MAX] {
            assert_eq!(line_for(file, line), EXPECTED_LINE, "{file:?}");
        }
    }
    let long = format!("/home/someone/{}lib.rs", "a/".repeat(2000));
    assert_eq!(line_for(&long, 1), EXPECTED_LINE);
    assert_eq!(PanicLine::new(None).to_string(), EXPECTED_LINE);
}

#[test]
fn the_repository_is_the_members_of_the_workspace() {
    let members = WORKSPACE_MANIFEST
        .lines()
        .find_map(|line| line.strip_prefix("members = "))
        .expect("the workspace lists its members");
    let mut members: Vec<String> = members
        .split('"')
        .skip(1)
        .step_by(2)
        .map(|member| format!("{member}/"))
        .collect();
    members.sort();
    let mut roots = OWN_SOURCE_ROOTS.map(str::to_owned).to_vec();
    roots.sort();
    assert_eq!(roots, members);
    assert!(
        roots
            .iter()
            .all(|root| is_own_source(&format!("{root}x.rs")))
    );
}

#[test]
fn a_panic_in_this_repository_writes_the_line_and_its_place() {
    if std::env::var_os(CHILD_VAR).is_some() {
        install_report();
        let panicked = thread::spawn(|| panic!("{CANARY}")).join();
        assert!(panicked.is_err(), "the thread panicked");
        return;
    }
    let mut child = Command::new(std::env::current_exe().expect("the test binary"))
        .args([TEST_NAME, "--exact", "--nocapture", "--test-threads=1"])
        .env(CHILD_VAR, "1")
        .env("RUST_BACKTRACE", "1")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("the copy starts");
    let deadline = Instant::now() + CHILD_LIMIT;
    let status = loop {
        if let Some(status) = child.try_wait().expect("the copy can be waited for") {
            break status;
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            panic!("the copy of the test binary did not end in time");
        }
        thread::sleep(POLL);
    };
    let mut stdout = String::new();
    let mut stderr = String::new();
    child
        .stdout
        .take()
        .expect("piped")
        .read_to_string(&mut stdout)
        .expect("readable");
    child
        .stderr
        .take()
        .expect("piped")
        .read_to_string(&mut stderr)
        .expect("readable");
    assert!(status.success(), "{stdout}");
    assert!(stdout.contains("1 passed"), "{stdout}");
    for output in [&stdout, &stderr] {
        assert!(!output.contains(CANARY), "the message reached the output");
        assert!(!output.contains("panicked"), "the panic reached the output");
    }
    // One line, the place in this file and a line number: no column, no backtrace.
    let line = stderr
        .strip_prefix(&format!("{EXPECTED_LINE} at {THIS_FILE}:"))
        .and_then(|rest| rest.strip_suffix('\n'))
        .unwrap_or_else(|| panic!("the output is one line with the place: {stderr:?}"));
    assert!(
        !line.is_empty() && line.bytes().all(|byte| byte.is_ascii_digit()),
        "{stderr:?}"
    );
}
