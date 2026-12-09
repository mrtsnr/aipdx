//! AIPDX core library: all business logic of the application.
//!
//! The crate has no Tauri or async runtime dependency, so it builds and tests
//! without WebKit. The desktop adapter and the command-line tools sit on top of it.

// Terminal output can carry transcript text, so the core never prints, not even in
// tests; `#[allow]` cannot lift a forbidden lint.
#![forbid(clippy::print_stdout, clippy::print_stderr, clippy::dbg_macro)]
// No unsafe code on Linux, so no `extern` declaration of a system function either.
// The macOS and Windows parts of the file opening gate will need system calls that
// the standard library does not wrap; there unsafe code is an error that only a
// local `#[allow(unsafe_code)]` on the reviewed call lifts.
#![cfg_attr(target_os = "linux", forbid(unsafe_code))]
#![cfg_attr(not(target_os = "linux"), deny(unsafe_code))]

// Declared in Cargo.toml ahead of its first caller (the index). This line only keeps
// cargo's unused-dependency warning quiet until then; remove it when the crate gets
// a real use.
use rusqlite as _;

pub mod dto;
pub mod export;
pub mod index;
pub mod issue;
pub mod pricing;
pub mod safefs;
pub mod sensitive;
pub mod settings;
pub mod transcript;
pub mod watch;

#[cfg(test)]
mod testutil;
