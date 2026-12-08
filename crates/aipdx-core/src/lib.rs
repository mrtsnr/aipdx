//! AIPDX core library: all business logic of the application.
//!
//! The crate has no Tauri or async runtime dependency, so it builds and tests
//! without WebKit. The desktop adapter and the command-line tools sit on top of it.

// Linked ahead of their first callers (the index and the TypeScript bindings) so the
// dependency graph and its supply-chain checks already cover them.
use rusqlite as _;
#[cfg(feature = "ts")]
use ts_rs as _;

pub mod export;
pub mod index;
pub mod pricing;
pub mod safefs;
pub mod settings;
pub mod transcript;
pub mod watch;

#[cfg(test)]
mod testutil;
