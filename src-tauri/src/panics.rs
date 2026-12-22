//! What a panic leaves in the terminal: one fixed line, and the place of the panic only
//! when it is in a source file of this repository.

use std::fmt;
use std::io::Write;
use std::panic::{self, PanicHookInfo};

/// The line that every panic writes to standard error, also one that is caught and
/// after which the application goes on, such as a panic of the indexer or of a
/// command: it reports the panic and says nothing of whether the process ends.
pub const PANIC_LINE: &str = "aipdx hit an internal error";

/// The source directories of the members of the workspace, as the compiler names the
/// files of a member in a panic location: relative to the workspace root, in every
/// profile and from whichever directory the build starts.
const OWN_SOURCE_ROOTS: [&str; 3] = ["crates/aipdx-core/", "crates/aipdx-cli/", "src-tauri/"];

/// The directory name that leads out of a directory.
const PARENT_DIRECTORY: &str = "..";

/// Replaces the panic hook with one that writes [`PANIC_LINE`] and nothing more but
/// the file and line of the panic when that file is in this repository. The message of
/// the panic is never written: it can hold a path or the text of a transcript. Neither
/// is a location in a dependency or in the standard library, which names the
/// directories they were built in, nor a column, nor a backtrace, whatever
/// `RUST_BACKTRACE` says. A panic still unwinds as before; the indexer turns its own
/// into a failed status, and a command into a failed call.
///
/// Called once at start, before any other thread runs.
pub fn install_report() {
    panic::set_hook(Box::new(report));
}

/// The line that a panic at a file and a line writes.
#[derive(Clone, Copy, Debug)]
pub struct PanicLine<'a> {
    own_location: Option<(&'a str, u32)>,
}

impl<'a> PanicLine<'a> {
    /// The line for a panic at `location`, a file and a line, which keeps the location
    /// only when its file is in this repository (see [`is_own_source`]).
    #[must_use]
    pub fn new(location: Option<(&'a str, u32)>) -> Self {
        Self {
            own_location: location.filter(|(file, _)| is_own_source(file)),
        }
    }
}

impl fmt::Display for PanicLine<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(PANIC_LINE)?;
        match self.own_location {
            Some((file, line)) => write!(f, " at {file}:{line}"),
            None => Ok(()),
        }
    }
}

/// Whether `file` names a source file of this repository: a relative path that starts
/// with one of the source directories of the workspace, made only of ASCII letters,
/// digits, `_`, `-`, `.` and `/`, and with no `..` among its parts. An absolute path,
/// a path with backslashes and a path of another directory are not.
#[must_use]
pub fn is_own_source(file: &str) -> bool {
    let plain = file
        .bytes()
        .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-' | b'.' | b'/'));
    plain
        && !file.split('/').any(|part| part == PARENT_DIRECTORY)
        && OWN_SOURCE_ROOTS.iter().any(|root| file.starts_with(root))
}

/// The panic hook. Writes without allocating; a failed write is dropped, so that the
/// hook cannot panic in turn.
fn report(info: &PanicHookInfo<'_>) {
    let location = info
        .location()
        .map(|location| (location.file(), location.line()));
    let _ = writeln!(std::io::stderr(), "{}", PanicLine::new(location));
}

#[cfg(test)]
mod tests;
