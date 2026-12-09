//! The single file-opening gate: deny-list and per-source allow-list checks.
//!
//! The deny list names the files the application never reads, whatever root they
//! sit under; the gate applies it to the real path of every file it opens.

mod deny;

pub use deny::{DenyContext, DenyList};
