//! Keeps panic messages out of the terminal and of every log.

use std::panic::{self, PanicHookInfo};

/// Replaces the panic hook with one that writes nothing, not even where the panic
/// happened: a message can hold a path or the text of a transcript, and a location in
/// a dependency names the directory it was built in. A panic still unwinds as before;
/// the indexer turns its own into a failed status, and a command into a failed call.
///
/// Called once at start, before any other thread runs.
pub fn silence() {
    panic::set_hook(Box::new(write_nothing));
}

/// The panic hook: drops what it is given.
const fn write_nothing(_: &PanicHookInfo<'_>) {}

#[cfg(test)]
mod tests;
