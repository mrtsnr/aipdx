//! `aipdx-cli`: headless scans and index statistics on top of `aipdx-core`.
//!
//! `aipdx-cli index --stats --data-dir <dir> --root <root>...` indexes the given
//! transcript roots into the index in the given data directory, which has no default,
//! and prints `name=number` lines only (see [`args::USAGE`] for the exit statuses).
//! Nothing it writes holds a path, a file name, transcript text, SQL or a message of
//! the system: an error is one line on stderr with a fixed identifier and message.
//!
//! The home directory (`HOME`, on Windows `USERPROFILE`) and the configuration
//! directory variables are read here, for the deny list of the gate; the core reads no
//! environment variable. There is no handler for Ctrl-C: a process stopped while it
//! indexes keeps what it committed, as every write of the index is a transaction of
//! its own in write-ahead log mode, and the next run reads on from there.

// All system access goes through the core crate, so this crate has no unsafe code,
// not even an `extern` declaration of a system function.
#![forbid(unsafe_code)]
// Output can carry what it is given, so it goes through the writers below only, as
// fixed text and counts.
#![forbid(clippy::print_stdout, clippy::print_stderr, clippy::dbg_macro)]

mod args;
mod stats;

use std::env;
use std::io::{self, Write};
use std::panic;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use aipdx_core::index::service::gate::HomeDirs;

use crate::args::{Command, USAGE};
use crate::stats::{Failure, Line, index_stats};

/// Where the home directory is named.
#[cfg(not(windows))]
const HOME_VAR: &str = "HOME";
#[cfg(windows)]
const HOME_VAR: &str = "USERPROFILE";
/// The configuration directory of Claude Code.
const CLAUDE_CONFIG_VAR: &str = "CLAUDE_CONFIG_DIR";
/// The directory of the identity profiles.
const ANTHROPIC_CONFIG_VAR: &str = "ANTHROPIC_CONFIG_DIR";
/// What every line on stderr starts with.
const PREFIX: &str = "aipdx-cli";
/// The line of a panic; its payload and place are not shown.
const PANIC_LINE: &str = "aipdx-cli: internal: the program stopped on an unexpected error";
/// Exit status, identifier and message when stdout cannot be written.
const OUTPUT_FAILED: (u8, &str, &str) = (1, "output.failed", "the output could not be written");
/// Exit status and identifier of a usage error.
const USAGE_FAILED: (u8, &str) = (2, "usage");

fn main() -> ExitCode {
    panic::set_hook(Box::new(|_| {
        // Nothing is left to do when stderr is closed.
        writeln!(io::stderr(), "{PANIC_LINE}").ok();
    }));
    match args::parse(env::args_os().skip(1)) {
        Ok(Command::Version) => print(&format!(
            "{} {}\n",
            env!("CARGO_PKG_NAME"),
            env!("CARGO_PKG_VERSION")
        )),
        Ok(Command::Help) => print(USAGE),
        Ok(Command::IndexStats { data_dir, roots }) => run_index_stats(&data_dir, &roots),
        Err(error) => {
            fail(USAGE_FAILED.1, error.message());
            // Nothing is left to do when stderr is closed.
            io::stderr().write_all(USAGE.as_bytes()).ok();
            ExitCode::from(USAGE_FAILED.0)
        }
    }
}

/// Runs `index --stats`, prints its lines and tells why it failed, if it did. Counts
/// that cannot be written give exit status 1 whatever else failed, as they are lost;
/// the line of the other failure still goes to stderr.
fn run_index_stats(data_dir: &Path, roots: &[PathBuf]) -> ExitCode {
    let outcome = match home_dirs() {
        Some(dirs) => index_stats(data_dir, roots, &dirs),
        None => stats::Outcome {
            lines: Vec::new(),
            failure: Some(Failure::NoHome),
        },
    };
    let printed = write_out(&counts(&outcome.lines));
    if let Some(failure) = outcome.failure {
        fail(failure.id(), failure.message());
        if printed {
            return ExitCode::from(failure.code());
        }
    }
    exit_of(printed)
}

/// The home and configuration directories from the environment; `None` without a
/// home directory. An empty variable counts as unset.
fn home_dirs() -> Option<HomeDirs> {
    let set = |name: &str| env::var_os(name).filter(|value| !value.is_empty());
    Some(HomeDirs {
        home: PathBuf::from(set(HOME_VAR)?),
        claude_config_dir: set(CLAUDE_CONFIG_VAR),
        anthropic_config_dir: set(ANTHROPIC_CONFIG_VAR).map(PathBuf::from),
    })
}

/// The lines as `name=number`, each ending in a newline.
fn counts(lines: &[Line]) -> String {
    lines
        .iter()
        .map(|(name, count)| format!("{name}={count}\n"))
        .collect()
}

/// Writes `text` to stdout: exit status 0, or 1 with an error line when it cannot.
fn print(text: &str) -> ExitCode {
    exit_of(write_out(text))
}

/// Writes `text` to stdout; false, after an error line, when it cannot.
fn write_out(text: &str) -> bool {
    let mut out = io::stdout().lock();
    let written = out.write_all(text.as_bytes()).and_then(|()| out.flush());
    if written.is_err() {
        fail(OUTPUT_FAILED.1, OUTPUT_FAILED.2);
    }
    written.is_ok()
}

/// Exit status 0 after a write to stdout, 1 after a failed one.
fn exit_of(written: bool) -> ExitCode {
    if written {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(OUTPUT_FAILED.0)
    }
}

/// Writes one error line to stderr.
fn fail(id: &str, message: &str) {
    // Nothing is left to do when stderr is closed.
    writeln!(io::stderr(), "{PREFIX}: {id}: {message}").ok();
}
