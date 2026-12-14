//! Read-only queries of the index for the history view.
//!
//! A query takes a connection, as a reader of the pool lends it, opens none and writes
//! nothing. It reads in one transaction of that connection, so that every part of its
//! answer comes from one state of the database, and ends the transaction before it
//! returns. The SQL texts are constants that take their values as named parameters.

mod cursor;
mod error;
mod projects;
mod sessions;
mod status;
#[cfg(test)]
mod tests;

pub use error::{Argument, QueryError};
pub use projects::list_projects;
pub use sessions::list_sessions;
pub use status::{StoredStatus, stored_status};

/// Most sessions on a page of the session list; [`list_sessions`] refuses a larger
/// `limit` and a `limit` of 0.
pub const SESSION_PAGE_MAX: u32 = 200;
