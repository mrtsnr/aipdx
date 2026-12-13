//! Calls of macros of this crate, of another crate of the workspace and of a crate
//! outside it.

#[macro_use]
mod macros;
pub mod calls;
pub mod far;
pub mod nested;
pub mod other;
