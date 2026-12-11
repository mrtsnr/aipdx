//! Configuration roots that hold transcripts.
//!
//! The configuration roots are found from the home directory and the configuration
//! directory the caller passes in; this module reads no environment variable. Every
//! look at the file system goes through the file gate ([`crate::safefs`]).

mod roots;

pub use roots::{RootCandidate, RootOrigin, default_candidates};
