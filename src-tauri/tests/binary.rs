//! The application binary itself, started where it cannot open a window: without a
//! display, a session bus or any variable of the caller, in a temporary home.

#![cfg(target_os = "linux")]

use std::io::Read;
use std::path::Path;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::thread;
use std::time::{Duration, Instant};

/// The exit status of a Rust program whose main thread panicked.
const PANIC_EXIT_CODE: i32 = 101;
/// The line that a panic writes, spelt out here so that a change of it shows.
const EXPECTED_LINE: &str = "aipdx hit an internal error";
/// How long the binary may run.
const LIMIT: Duration = Duration::from_secs(60);
/// How often the binary is checked for its end.
const POLL: Duration = Duration::from_millis(20);
/// Text that the panic of a failed start holds, or the default panic hook writes.
const PANIC_TEXT: [&str; 4] = ["panicked", "BoolError", "initialize", "RUST_BACKTRACE"];
/// Parts of the absolute paths that a panic location holds: the home of the build
/// machine, the registry of the dependencies and a source file.
const PATH_TEXT: [&str; 3] = ["/home/", ".cargo/registry", ".rs:"];

#[test]
fn a_start_that_panics_in_a_dependency_writes_the_fixed_line_alone() {
    let home = tempfile::tempdir().expect("a temporary home");
    let mut child = start(home.path());
    let status = wait(&mut child);
    let output = output_of(&mut child);
    assert_eq!(
        status.code(),
        Some(PANIC_EXIT_CODE),
        "the start panics without a display"
    );
    let workspace = std::env::current_dir().expect("the working directory");
    let workspace = workspace.to_string_lossy();
    let home_path = home.path().to_string_lossy();
    let forbidden = PANIC_TEXT
        .iter()
        .chain(&PATH_TEXT)
        .copied()
        .chain([workspace.as_ref(), home_path.as_ref()]);
    for text in forbidden {
        assert!(!output.contains(text), "the output holds {text:?}");
    }
    // The panic is in the windowing library: no place, no backtrace, nothing more.
    assert_eq!(output, format!("{EXPECTED_LINE}\n"));
}

/// Starts the binary in `home` with a clean environment: no `DISPLAY`,
/// `WAYLAND_DISPLAY` or session bus, so no window can open.
fn start(home: &Path) -> Child {
    Command::new(env!("CARGO_BIN_EXE_aipdx"))
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("HOME", home)
        .env("XDG_DATA_HOME", home.join("data"))
        .env("XDG_CONFIG_HOME", home.join("config"))
        .env("XDG_CACHE_HOME", home.join("cache"))
        .env("RUST_BACKTRACE", "1")
        .current_dir(home)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("the binary starts")
}

/// Waits for `child` to end, and ends it when it runs past the limit.
fn wait(child: &mut Child) -> ExitStatus {
    let deadline = Instant::now() + LIMIT;
    loop {
        if let Some(status) = child.try_wait().expect("the binary can be waited for") {
            return status;
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            panic!("the binary did not end in time");
        }
        thread::sleep(POLL);
    }
}

/// Everything `child` wrote, standard output and standard error.
fn output_of(child: &mut Child) -> String {
    let mut output = String::new();
    for pipe in [
        child
            .stdout
            .take()
            .map(|out| Box::new(out) as Box<dyn Read>),
        child
            .stderr
            .take()
            .map(|err| Box::new(err) as Box<dyn Read>),
    ] {
        let mut bytes = Vec::new();
        pipe.expect("piped")
            .read_to_end(&mut bytes)
            .expect("readable");
        output.push_str(&String::from_utf8_lossy(&bytes));
    }
    output
}
