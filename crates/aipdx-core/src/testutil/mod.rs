//! Shared helpers for unit tests (synthetic fixtures only).

pub(crate) mod random;

use std::env;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use crate::index::db::DbError;
use crate::index::pool::{PooledReader, ReaderPool};

/// How long a test waits for a lock it released to become free again.
const RELEASE_TIMEOUT: Duration = Duration::from_secs(5);
/// Pause between two attempts to take a released lock.
const RETRY_PAUSE: Duration = Duration::from_millis(10);
/// How long a test waits for a reader of the index.
const READER_TIMEOUT: Duration = Duration::from_secs(5);
/// Environment variable that hands a child test its working directory.
const CHILD_DIR_VAR: &str = "AIPDX_TEST_CHILD_DIR";
/// What the test harness prints when exactly one test ran and passed.
const ONE_TEST_PASSED: &str = "test result: ok. 1 passed;";
/// Shell that sets the file creation mask of the child before it starts it.
#[cfg(unix)]
const SHELL: &str = "/bin/sh";
/// Sets the mask given as the first argument, then runs the remaining arguments.
#[cfg(unix)]
const SET_MASK_AND_RUN: &str = "umask \"$1\" && shift && exec \"$@\"";
/// A file creation mask that removes no bit.
#[cfg(unix)]
const NO_MASK: &str = "000";
/// Permission bits with the set-user-ID, set-group-ID and sticky bits.
#[cfg(unix)]
const MODE_BITS: u32 = 0o7777;

/// The directory handed to a child test, or `None` when the test was not started by
/// [`run_child`]: a child test then does nothing, so that `cargo test -- --ignored`
/// passes it.
pub(crate) fn child_dir() -> Option<PathBuf> {
    env::var_os(CHILD_DIR_VAR).map(PathBuf::from)
}

/// Runs the ignored test `test` of the module `module` (its `module_path!()`) in a new
/// process of this test program, with `dir` as its directory. Panics with the output
/// of the child unless exactly that test ran and passed.
pub(crate) fn run_child(module: &str, test: &str, dir: &Path) {
    let program = env::current_exe().expect("path of the test program");
    run(Command::new(program), module, test, dir);
}

/// Like [`run_child`], with a file creation mask that removes no bit, so that every
/// mode the child sees is the mode the code asked for.
#[cfg(unix)]
pub(crate) fn run_child_without_mask(module: &str, test: &str, dir: &Path) {
    let program = env::current_exe().expect("path of the test program");
    let mut command = Command::new(SHELL);
    command
        .args(["-c", SET_MASK_AND_RUN, SHELL, NO_MASK])
        .arg(program);
    run(command, module, test, dir);
}

/// The permission bits of `path`, without following a link.
#[cfg(unix)]
pub(crate) fn mode_of(path: &Path) -> u32 {
    use std::os::unix::fs::PermissionsExt;
    let meta = std::fs::symlink_metadata(path).expect("metadata of a test file");
    meta.permissions().mode() & MODE_BITS
}

/// Gives `path` the permission bits `mode`.
#[cfg(unix)]
pub(crate) fn set_mode(path: &Path, mode: u32) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).expect("set a mode");
}

/// Calls `attempt` until it takes a lock that was just released, and returns what it
/// took. Panics when the lock is still held after [`RELEASE_TIMEOUT`].
///
/// Tests run in parallel threads, and some of them start child processes. A child
/// that is being started holds a copy of every open handle of the test program until
/// it runs its own program, so a lock released in that moment stays held a little
/// longer. A lock that is never released still makes the test fail.
pub(crate) fn retry_until_released<T>(mut attempt: impl FnMut() -> Option<T>) -> T {
    let deadline = Instant::now() + RELEASE_TIMEOUT;
    loop {
        if let Some(taken) = attempt() {
            return taken;
        }
        assert!(
            Instant::now() < deadline,
            "the lock was still held after {RELEASE_TIMEOUT:?}"
        );
        thread::sleep(RETRY_PAUSE);
    }
}

/// A reader of `pool`; panics when the pool has none left, or none within
/// [`READER_TIMEOUT`], see [`ask_for_reader`].
pub(crate) fn take_reader(pool: &ReaderPool) -> PooledReader {
    ask_for_reader(pool).expect("a pool with a connection left")
}

/// What a request for a reader of `pool`, made in another thread, returns. Panics when
/// it returns nothing within [`READER_TIMEOUT`], so that a pool that lost a connection
/// fails the test instead of leaving it waiting; the request that still waits is left
/// behind.
///
/// The thread drops its handle of the pool before it replies, so that once this
/// returns, the thread holds nothing of the pool: what the caller drops after that
/// decides alone when the connections close and the lock is released.
pub(crate) fn ask_for_reader(pool: &ReaderPool) -> Result<PooledReader, DbError> {
    let pool = pool.clone();
    let (sender, taken) = mpsc::channel();
    thread::spawn(move || {
        let reply = pool.get();
        drop(pool);
        sender.send(reply).ok();
    });
    taken
        .recv_timeout(READER_TIMEOUT)
        .expect("a reply within the time limit")
}

fn run(mut command: Command, module: &str, test: &str, dir: &Path) {
    // The harness names tests by their path below the crate.
    let module = module.split_once("::").map_or("", |(_, below)| below);
    let name = format!("{module}::{test}");
    let output = command
        .args([name.as_str(), "--exact", "--ignored", "--test-threads=1"])
        .env(CHILD_DIR_VAR, dir)
        .output()
        .expect("start the child test");
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success() && stdout.contains(ONE_TEST_PASSED),
        "child test {name} failed:\n{stdout}\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
}
