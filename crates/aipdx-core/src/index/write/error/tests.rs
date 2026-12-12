//! Tests of the errors of writing the index: those of planning a pass become errors of
//! indexing, and none of them prints a path or text.

use rusqlite::ErrorCode;
use rusqlite::ffi::{self, SQLITE_CONSTRAINT_UNIQUE};

use super::WriteError;
use crate::index::migrate::DatabaseFailure;
use crate::index::scan::ScanError;

/// Stands for a path and a statement in the message of a database error.
const CANARY: &str = "/home/canary/projects/p/s.jsonl INSERT INTO files";
const UNSUPPORTED_TEXT: &str = "indexing transcripts is not supported on this platform";

#[test]
fn scan_errors_become_write_errors() {
    let failure = DatabaseFailure {
        code: Some(ErrorCode::ConstraintViolation),
        extended_code: Some(SQLITE_CONSTRAINT_UNIQUE),
    };
    assert_eq!(
        WriteError::from(ScanError::Database(failure)),
        WriteError::Database(failure)
    );
    assert_eq!(
        WriteError::from(ScanError::Unsupported),
        WriteError::Unsupported
    );
    assert_eq!(WriteError::Unsupported.to_string(), UNSUPPORTED_TEXT);
    assert_eq!(format!("{:?}", WriteError::Unsupported), "Unsupported");
    assert_eq!(
        WriteError::Database(failure).to_string(),
        format!(
            "the index could not be written: database error ConstraintViolation (extended code {SQLITE_CONSTRAINT_UNIQUE})"
        )
    );
}

#[test]
fn write_errors_from_a_scan_print_no_path_or_text() {
    let refused = rusqlite::Error::SqliteFailure(
        ffi::Error::new(SQLITE_CONSTRAINT_UNIQUE),
        Some(format!("UNIQUE constraint failed: {CANARY}")),
    );
    assert!(refused.to_string().contains(CANARY), "SQLite quotes it");
    let errors = [
        WriteError::from(ScanError::from(refused)),
        WriteError::from(ScanError::Unsupported),
    ];
    for error in errors {
        for output in [format!("{error:?}"), error.to_string()] {
            for quoted in ["canary", "/", "INSERT", "files", "jsonl"] {
                assert!(!output.contains(quoted), "{output}");
            }
        }
    }
}
