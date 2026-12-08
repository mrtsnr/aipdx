//! AIPDX core library: all business logic of the application.
//!
//! The crate has no Tauri or async runtime dependency, so it builds and tests
//! without WebKit. The desktop adapter and the command-line tools sit on top of it.

// Declared in Cargo.toml ahead of their first callers (the index and the TypeScript
// bindings). These lines only keep cargo's unused-dependency warning quiet until
// then; remove each one when its crate gets a real use.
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
