//! Tests of the errors of the queries: they keep the codes of a database error and
//! print no path, SQL text or transcript text.

use std::error::Error;

use rusqlite::ErrorCode;
use rusqlite::ffi::{self, SQLITE_CONSTRAINT_UNIQUE};

use super::{Argument, QueryError};
use crate::index::db::DbError;
use crate::index::migrate::DatabaseFailure;

/// Stands for a path, a statement and transcript text in the message of a database
/// error.
const CANARY: &str = "/home/canary/projects/p SELECT title FROM sessions";

#[test]
fn errors_say_what_failed_without_values() {
    let failure = DatabaseFailure {
        code: Some(ErrorCode::DatabaseBusy),
        extended_code: Some(5),
    };
    let cases = [
        (
            QueryError::Database(failure),
            "the index could not be read: database error DatabaseBusy (extended code 5)",
        ),
        (
            QueryError::Pool(DbError::NoReader),
            "no reader of the index: no read-only connection of the index is left",
        ),
        (QueryError::InvalidCursor, "the page cursor is not valid"),
        (
            QueryError::InvalidArgument(Argument::Limit),
            "the page limit is not valid",
        ),
        (
            QueryError::InvalidArgument(Argument::SessionId),
            "the session id is not valid",
        ),
        (
            QueryError::InvalidArgument(Argument::AgentId),
            "the subagent id is not valid",
        ),
        (QueryError::NotFound, "the session was not found"),
        (QueryError::Unexpected, "the index held an unexpected value"),
    ];
    for (error, text) in cases {
        assert_eq!(error.to_string(), text);
    }
}

#[test]
fn database_errors_keep_their_codes_only() {
    let refused = rusqlite::Error::SqliteFailure(
        ffi::Error::new(SQLITE_CONSTRAINT_UNIQUE),
        Some(format!("UNIQUE constraint failed: {CANARY}")),
    );
    assert!(refused.to_string().contains(CANARY), "SQLite quotes it");
    let error = QueryError::from(refused);
    assert_eq!(
        error,
        QueryError::Database(DatabaseFailure {
            code: Some(ErrorCode::ConstraintViolation),
            extended_code: Some(SQLITE_CONSTRAINT_UNIQUE),
        })
    );
    let input = rusqlite::Error::SqlInputError {
        error: ffi::Error::new(ffi::SQLITE_ERROR),
        msg: format!("no such column: {CANARY}"),
        sql: CANARY.to_owned(),
        offset: 3,
    };
    let rusqlite_only =
        rusqlite::Error::InvalidColumnType(1, CANARY.to_owned(), rusqlite::types::Type::Text);
    let errors = [
        error,
        QueryError::from(input),
        QueryError::from(rusqlite_only),
        QueryError::from(DbError::NoReader),
    ];
    for error in errors {
        for output in [
            format!("{error:?}"),
            format!("{error:#?}"),
            error.to_string(),
        ] {
            for quoted in ["canary", "/", "SELECT", "sessions", "title"] {
                assert!(!output.contains(quoted), "{output}");
            }
        }
    }
    assert_eq!(
        QueryError::from(rusqlite::Error::QueryReturnedNoRows),
        QueryError::Database(DatabaseFailure {
            code: None,
            extended_code: None,
        })
    );
}

#[test]
fn a_pool_error_is_the_source() {
    let error = QueryError::from(DbError::NoReader);
    assert_eq!(error, QueryError::Pool(DbError::NoReader));
    let source = error.source().expect("a source");
    assert_eq!(source.to_string(), DbError::NoReader.to_string());
    assert!(QueryError::InvalidCursor.source().is_none());
}
