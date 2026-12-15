use std::io::Read;
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use super::silence;

/// Set for the copy of the test binary that panics; the test that sees it panics a
/// thread under the silent hook instead of starting the copy.
const CHILD_VAR: &str = "AIPDX_PANIC_HOOK_CHILD";
/// A message that must not reach the output.
const CANARY: &str = "canary-3d1f0b panic text from a transcript";
/// The full name of the test, as the test binary filters it.
const TEST_NAME: &str = "panics::tests::a_panic_writes_nothing_to_the_terminal";
/// How long the copy of the test binary may run.
const CHILD_LIMIT: Duration = Duration::from_secs(60);
/// How often the copy is checked for its end.
const POLL: Duration = Duration::from_millis(20);

#[test]
fn a_panic_writes_nothing_to_the_terminal() {
    if std::env::var_os(CHILD_VAR).is_some() {
        silence();
        let panicked = thread::spawn(|| panic!("{CANARY}")).join();
        assert!(panicked.is_err(), "the thread panicked");
        return;
    }
    let mut child = Command::new(std::env::current_exe().expect("the test binary"))
        .args([TEST_NAME, "--exact", "--nocapture", "--test-threads=1"])
        .env(CHILD_VAR, "1")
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
}
