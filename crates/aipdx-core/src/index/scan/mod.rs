//! Configuration roots that hold transcripts.
//!
//! The configuration roots are found from the home directory and the configuration
//! directory the caller passes in; this module reads no environment variable. Every
//! look at the file system goes through the file gate ([`crate::safefs`]).

mod roots;
#[cfg(all(test, unix))]
mod tests;

pub use roots::{
    AcceptedRoot, RootCandidate, RootOrigin, RootReport, RootState, default_candidates,
    resolve_roots,
};
