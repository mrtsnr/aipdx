use std::collections::BTreeSet;
use std::io;

use rusqlite::ErrorCode;
use serde_json::{Value, json};

use super::{AppError, ErrorKind};
use crate::index::db::{DbError, Setting};
use crate::index::fsmode::IndexFile;
use crate::index::migrate::{DatabaseFailure, SchemaError};
use crate::index::query::{Argument, QueryError};
use crate::index::write::WriteError;

/// Every kind with its name on the wire.
const ALL_KINDS: [(ErrorKind, &str); 14] = [
    (ErrorKind::IndexUnavailable, "index.unavailable"),
    (ErrorKind::IndexMissing, "index.missing"),
    (ErrorKind::IndexNotReady, "index.not_ready"),
    (ErrorKind::IndexNewerSchema, "index.newer_schema"),
    (ErrorKind::IndexUnusable, "index.unusable"),
    (ErrorKind::IndexBusy, "index.busy"),
    (ErrorKind::IndexCorrupt, "index.corrupt"),
    (ErrorKind::IndexFailed, "index.failed"),
    (ErrorKind::IndexSetupFailed, "index.setup_failed"),
    (ErrorKind::IndexCrashed, "index.crashed"),
    (ErrorKind::InvalidCursor, "query.invalid_cursor"),
    (ErrorKind::InvalidArgument, "query.invalid_argument"),
    (ErrorKind::NotFound, "query.not_found"),
    (ErrorKind::Internal, "internal"),
];

/// Every kind with its fixed message, in the order of [`ALL_KINDS`]. Its length is the
/// length of that list, so a kind added there fails to compile here until its message
/// is pinned.
const MESSAGES: [(ErrorKind, &str); ALL_KINDS.len()] = [
    (ErrorKind::IndexUnavailable, "the index is not open yet"),
    (
        ErrorKind::IndexMissing,
        "the index database does not exist yet",
    ),
    (
        ErrorKind::IndexNotReady,
        "the index database is not ready yet",
    ),
    (
        ErrorKind::IndexNewerSchema,
        "the index database belongs to a newer version",
    ),
    (
        ErrorKind::IndexUnusable,
        "the index database cannot be used",
    ),
    (ErrorKind::IndexBusy, "the index database is busy"),
    (ErrorKind::IndexCorrupt, "the index database is damaged"),
    (
        ErrorKind::IndexFailed,
        "the index database could not be read or written",
    ),
    (
        ErrorKind::IndexSetupFailed,
        "the transcript folders could not be prepared for reading",
    ),
    (ErrorKind::IndexCrashed, "indexing hit an unexpected error"),
    (ErrorKind::InvalidCursor, "the page cursor is not valid"),
    (
        ErrorKind::InvalidArgument,
        "an argument of the request is not valid",
    ),
    (ErrorKind::NotFound, "the session was not found"),
    (ErrorKind::Internal, "an unexpected error occurred"),
];

/// Longest kind the frontend keeps, as its identifier pattern allows.
const MAX_KIND_LEN: usize = 64;
/// Kinds that only the frontend's IPC module may give.
const RUNTIME_KIND_PREFIX: &str = "ipc.";

/// A SQLite failure with the given primary code.
const fn failure(code: Option<ErrorCode>) -> DatabaseFailure {
    DatabaseFailure {
        code,
        extended_code: None,
    }
}

/// Every form of index failure, with the kind it maps to. The numbers in them are
/// values that must not reach the message.
fn db_errors() -> Vec<(DbError, ErrorKind)> {
    let busy = failure(Some(ErrorCode::DatabaseBusy));
    vec![
        (DbError::Missing, ErrorKind::IndexMissing),
        (
            DbError::NotReady {
                found: 7,
                expected: 9,
            },
            ErrorKind::IndexNotReady,
        ),
        (
            DbError::Schema(SchemaError::NewerSchema {
                found: 12_345,
                supported: 3,
            }),
            ErrorKind::IndexNewerSchema,
        ),
        (
            DbError::Schema(SchemaError::SqliteTooOld { found: None }),
            ErrorKind::IndexUnusable,
        ),
        (
            DbError::Schema(SchemaError::UnknownDatabase),
            ErrorKind::IndexUnusable,
        ),
        (
            DbError::Schema(SchemaError::InvalidVersion),
            ErrorKind::IndexUnusable,
        ),
        (
            DbError::Schema(SchemaError::ForeignKeyViolation),
            ErrorKind::IndexUnusable,
        ),
        (
            DbError::Schema(SchemaError::TemporaryObjectClash),
            ErrorKind::IndexUnusable,
        ),
        (
            DbError::Schema(SchemaError::Database(busy)),
            ErrorKind::IndexBusy,
        ),
        (
            DbError::EmptyDatabaseOfAnotherProgram,
            ErrorKind::IndexUnusable,
        ),
        (
            DbError::DataDir(io::ErrorKind::PermissionDenied),
            ErrorKind::IndexUnusable,
        ),
        (DbError::NotADirectory, ErrorKind::IndexUnusable),
        (
            DbError::NotARegularFile(IndexFile::Wal),
            ErrorKind::IndexUnusable,
        ),
        (
            DbError::File(IndexFile::Database, io::ErrorKind::NotFound),
            ErrorKind::IndexUnusable,
        ),
        (
            DbError::Lock(io::ErrorKind::WouldBlock),
            ErrorKind::IndexUnusable,
        ),
        (
            DbError::Setting(Setting::BusyTimeout),
            ErrorKind::IndexUnusable,
        ),
        (DbError::Database(busy), ErrorKind::IndexBusy),
        (DbError::NoReader, ErrorKind::IndexFailed),
    ]
}

/// Every form of failure that stops writing the index, with the kind it maps to.
fn write_errors() -> Vec<(WriteError, ErrorKind)> {
    let mut errors: Vec<_> = FAILURES
        .into_iter()
        .map(|(code, kind)| {
            let failure = DatabaseFailure {
                code,
                extended_code: Some(i32::MAX),
            };
            (WriteError::Database(failure), kind)
        })
        .collect();
    errors.push((WriteError::Unsupported, ErrorKind::IndexSetupFailed));
    errors
}

/// Every form of failure of a query, with the kind it maps to: each SQLite code and
/// each index failure, as the query meets them, and each refusal of the query itself.
fn query_errors() -> Vec<(QueryError, ErrorKind)> {
    let mut errors: Vec<_> = FAILURES
        .into_iter()
        .map(|(code, kind)| {
            let failure = DatabaseFailure {
                code,
                extended_code: Some(i32::MAX),
            };
            (QueryError::Database(failure), kind)
        })
        .collect();
    errors.extend(
        db_errors()
            .into_iter()
            .map(|(error, kind)| (QueryError::Pool(error), kind)),
    );
    errors.extend([
        (QueryError::InvalidCursor, ErrorKind::InvalidCursor),
        (
            QueryError::InvalidArgument(Argument::Limit),
            ErrorKind::InvalidArgument,
        ),
        (
            QueryError::InvalidArgument(Argument::SessionId),
            ErrorKind::InvalidArgument,
        ),
        (
            QueryError::InvalidArgument(Argument::AgentId),
            ErrorKind::InvalidArgument,
        ),
        (QueryError::NotFound, ErrorKind::NotFound),
        (QueryError::Unexpected, ErrorKind::Internal),
    ]);
    errors
}

/// SQLite codes with the kind each maps to; `None` is an error of rusqlite itself.
const FAILURES: [(Option<ErrorCode>, ErrorKind); 9] = [
    (Some(ErrorCode::DatabaseBusy), ErrorKind::IndexBusy),
    (Some(ErrorCode::DatabaseLocked), ErrorKind::IndexBusy),
    (Some(ErrorCode::DatabaseCorrupt), ErrorKind::IndexCorrupt),
    (Some(ErrorCode::NotADatabase), ErrorKind::IndexCorrupt),
    (Some(ErrorCode::DiskFull), ErrorKind::IndexFailed),
    (Some(ErrorCode::SystemIoFailure), ErrorKind::IndexFailed),
    (Some(ErrorCode::PermissionDenied), ErrorKind::IndexFailed),
    (Some(ErrorCode::OutOfMemory), ErrorKind::IndexFailed),
    (None, ErrorKind::Internal),
];

fn kind_name(kind: ErrorKind) -> String {
    match serde_json::to_value(kind).expect("serializes") {
        Value::String(name) => name,
        other => panic!("a kind serializes as a string, not as {other}"),
    }
}

#[test]
fn kinds_are_listed_whole() {
    // A new kind fails to compile here until it is added to the list above.
    let position = |kind: ErrorKind| match kind {
        ErrorKind::IndexUnavailable => 0,
        ErrorKind::IndexMissing => 1,
        ErrorKind::IndexNotReady => 2,
        ErrorKind::IndexNewerSchema => 3,
        ErrorKind::IndexUnusable => 4,
        ErrorKind::IndexBusy => 5,
        ErrorKind::IndexCorrupt => 6,
        ErrorKind::IndexFailed => 7,
        ErrorKind::IndexSetupFailed => 8,
        ErrorKind::IndexCrashed => 9,
        ErrorKind::InvalidCursor => 10,
        ErrorKind::InvalidArgument => 11,
        ErrorKind::NotFound => 12,
        ErrorKind::Internal => 13,
    };
    for (listed, (kind, _)) in ALL_KINDS.into_iter().enumerate() {
        assert_eq!(position(kind), listed);
    }
}

#[test]
fn kinds_have_their_names_on_the_wire() {
    for (kind, name) in ALL_KINDS {
        assert_eq!(kind_name(kind), name);
    }
}

#[test]
fn kinds_have_their_fixed_messages() {
    for ((kind, message), (listed, _)) in MESSAGES.into_iter().zip(ALL_KINDS) {
        assert_eq!(kind, listed);
        assert_eq!(kind.message(), message, "{kind:?}");
    }
}

#[test]
fn error_kinds_are_identifiers_and_not_runtime_kinds() {
    let mut names = BTreeSet::new();
    for (kind, _) in ALL_KINDS {
        let name = kind_name(kind);
        let identifier = !name.is_empty()
            && name.len() <= MAX_KIND_LEN
            && name
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b"_.:-".contains(&byte));
        assert!(identifier, "{name} is not an identifier");
        assert!(
            !name.starts_with(RUNTIME_KIND_PREFIX),
            "{name} is a runtime kind"
        );
        assert!(names.insert(name), "two kinds share a name");
    }
}

#[test]
fn app_error_serializes_kind_and_fixed_message() {
    for (kind, name) in ALL_KINDS {
        assert_eq!(
            serde_json::to_value(AppError::new(kind)).expect("serializes"),
            json!({"kind": name, "message": kind.message()})
        );
    }
    assert_eq!(
        serde_json::to_value(AppError::new(ErrorKind::NotFound)).expect("serializes"),
        json!({"kind": "query.not_found", "message": "the session was not found"})
    );
}

#[test]
fn app_error_message_names_no_value() {
    let mut messages = BTreeSet::new();
    for (kind, _) in ALL_KINDS {
        let message = kind.message();
        assert!(!message.is_empty());
        assert!(
            message
                .bytes()
                .all(|byte| byte.is_ascii_lowercase() || byte == b' '),
            "the message of {kind:?} holds more than lower-case words"
        );
        assert!(messages.insert(message), "two kinds share a message");
    }
    for (error, _) in db_errors() {
        let sent = AppError::from(error);
        assert_eq!(sent.message, sent.kind.message());
    }
    for (error, _) in write_errors() {
        let sent = AppError::from(error);
        assert_eq!(sent.message, sent.kind.message());
    }
    for (error, _) in query_errors() {
        let sent = AppError::from(error);
        assert_eq!(sent.message, sent.kind.message());
    }
}

#[test]
fn index_failures_map_to_their_kinds() {
    for (error, kind) in db_errors() {
        assert_eq!(AppError::from(error).kind, kind, "{error:?}");
    }
}

#[test]
fn write_failures_map_to_their_kinds() {
    for (error, kind) in write_errors() {
        assert_eq!(AppError::from(error).kind, kind, "{error:?}");
    }
}

#[test]
fn query_failures_map_to_their_kinds() {
    for (error, kind) in query_errors() {
        assert_eq!(AppError::from(error).kind, kind, "{error:?}");
    }
}

#[test]
fn query_failures_are_listed_whole() {
    // A new variant fails to compile here until it is added to the list above.
    let position = |error: QueryError| match error {
        QueryError::Database(_) => 0,
        QueryError::Pool(_) => 1,
        QueryError::InvalidCursor => 2,
        QueryError::InvalidArgument(Argument::Limit) => 3,
        QueryError::InvalidArgument(Argument::SessionId) => 4,
        QueryError::InvalidArgument(Argument::AgentId) => 5,
        QueryError::NotFound => 6,
        QueryError::Unexpected => 7,
    };
    let listed: BTreeSet<usize> = query_errors()
        .into_iter()
        .map(|(error, _)| position(error))
        .collect();
    assert_eq!(listed, (0..=7).collect());
}

#[test]
fn sqlite_codes_map_to_their_kinds() {
    for (code, kind) in FAILURES {
        let failure = DatabaseFailure {
            code,
            extended_code: Some(i32::MAX),
        };
        assert_eq!(
            AppError::from(DbError::Database(failure)).kind,
            kind,
            "{code:?}"
        );
        let schema = DbError::Schema(SchemaError::Database(failure));
        assert_eq!(AppError::from(schema).kind, kind, "{code:?}");
    }
}

#[cfg(feature = "ts")]
#[test]
fn kinds_are_a_union_of_strings_in_typescript() {
    use ts_rs::{Config, TS};

    let cfg = Config::new();
    let union = ALL_KINDS
        .iter()
        .map(|(_, name)| format!("\"{name}\""))
        .collect::<Vec<_>>()
        .join(" | ");
    assert_eq!(ErrorKind::inline(&cfg), union);
    let error = AppError::inline(&cfg);
    assert!(error.contains("\nkind: ErrorKind, "), "{error}");
    assert!(error.contains("\nmessage: string, }"), "{error}");
}
