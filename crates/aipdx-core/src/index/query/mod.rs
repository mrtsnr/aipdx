//! Read-only queries of the index for the history view.
//!
//! A query takes a connection, as a reader of the pool lends it, opens none and writes
//! nothing. It reads in one transaction of that connection, so that every part of its
//! answer comes from one state of the database, and ends the transaction before it
//! returns. The SQL texts are constants that take their values as named parameters.

mod cursor;
mod error;
mod preview;
mod projects;
mod session_view;
mod sessions;
mod status;
#[cfg(test)]
mod tests;

pub use error::{Argument, QueryError};
pub use projects::list_projects;
pub use session_view::get_session;
pub use sessions::list_sessions;
pub use status::{StoredStatus, stored_status};

/// Most sessions on a page of the session list; [`list_sessions`] refuses a larger
/// `limit` and a `limit` of 0.
pub const SESSION_PAGE_MAX: u32 = 200;
/// Most messages on a page of a session; [`get_session`] refuses a larger `limit` and a
/// `limit` of 0.
pub const MESSAGE_PAGE_MAX: u32 = 200;

/// The page size asked for, when it is within 1 to `most`.
fn page_limit(limit: u32, most: u32) -> Result<usize, QueryError> {
    let refused = QueryError::InvalidArgument(Argument::Limit);
    if !(1..=most).contains(&limit) {
        return Err(refused);
    }
    usize::try_from(limit).map_err(|_| refused)
}
