//! Text-free description of a transcript line that could not be parsed.
//!
//! The message of a `serde_json` error quotes the offending value (for example
//! `invalid type: string "…"`), so it is never kept: [`ParseIssue`] stores only the
//! error class and its position, and nothing in it can carry transcript text.

use std::fmt;

use serde::Serialize;
use serde_json::error::Category;

/// Class of the failure, as reported by the JSON parser.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum IssueCategory {
    /// The line could not be read.
    Io,
    /// The line is not valid JSON.
    Syntax,
    /// The JSON is valid but does not have the expected shape.
    Data,
    /// The line ends in the middle of a JSON value.
    Eof,
}

impl IssueCategory {
    /// The name stored in the index, the same as the serialized one.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Io => "io",
            Self::Syntax => "syntax",
            Self::Data => "data",
            Self::Eof => "eof",
        }
    }
}

/// Stable code of the failure, kept in the index and shown in the parse issue list.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum IssueCode {
    /// Reading the line failed.
    ReadFailed,
    /// The line is not valid JSON.
    InvalidJson,
    /// A field has a value of an unexpected type or is missing.
    UnexpectedValue,
    /// The line is cut off, typically while the file is being written.
    TruncatedLine,
}

impl IssueCode {
    /// The name used in storage and in the user interface.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::ReadFailed => "read_failed",
            Self::InvalidJson => "invalid_json",
            Self::UnexpectedValue => "unexpected_value",
            Self::TruncatedLine => "truncated_line",
        }
    }
}

/// A transcript line that could not be parsed, without any of its text.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize)]
pub struct ParseIssue {
    /// Class of the failure.
    pub category: IssueCategory,
    /// One-based line number in the transcript file.
    pub line: u64,
    /// One-based column within the line, as reported by the parser; 0 means that the
    /// parser reported no position, as for a read failure ([`IssueCategory::Io`]).
    pub column: u64,
    /// Stable code of the failure.
    pub code: IssueCode,
}

impl ParseIssue {
    /// Describes a JSON error of the given transcript line. The error's message is
    /// dropped; only its class and column are kept.
    pub fn from_json_error(error: &serde_json::Error, line: u64) -> Self {
        let (category, code) = match error.classify() {
            Category::Io => (IssueCategory::Io, IssueCode::ReadFailed),
            Category::Syntax => (IssueCategory::Syntax, IssueCode::InvalidJson),
            Category::Data => (IssueCategory::Data, IssueCode::UnexpectedValue),
            Category::Eof => (IssueCategory::Eof, IssueCode::TruncatedLine),
        };
        let column = u64::try_from(error.column()).unwrap_or(u64::MAX);
        Self {
            category,
            line,
            column,
            code,
        }
    }
}

impl fmt::Display for ParseIssue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "unreadable transcript line {} at column {}: {}",
            self.line,
            self.column,
            self.code.as_str()
        )
    }
}

#[cfg(test)]
mod tests {
    use std::io;

    use serde::Deserialize;

    use super::{IssueCategory, IssueCode, ParseIssue};

    const CANARY: &str = "canary-51c9-secret-value";
    const LINE: u64 = 42;

    #[derive(Debug, Deserialize)]
    struct Counter {
        #[serde(rename = "n")]
        _n: u64,
    }

    /// A reader whose every read fails with an error that quotes the canary.
    struct FailingReader;

    impl io::Read for FailingReader {
        fn read(&mut self, _buf: &mut [u8]) -> io::Result<usize> {
            Err(io::Error::other(CANARY))
        }
    }

    fn json_error(input: &str) -> serde_json::Error {
        serde_json::from_str::<Counter>(input).expect_err("input must not parse")
    }

    fn all_outputs(issue: &ParseIssue) -> [String; 3] {
        [
            format!("{issue:?}"),
            issue.to_string(),
            serde_json::to_string(issue).expect("serializable"),
        ]
    }

    #[test]
    fn keeps_no_part_of_the_error_message() {
        let error = json_error(&format!("{{\"n\":\"{CANARY}\"}}"));
        // The raw message does quote the value, which is why it is dropped.
        assert!(error.to_string().contains(CANARY));
        let issue = ParseIssue::from_json_error(&error, LINE);
        for output in all_outputs(&issue) {
            assert!(!output.contains(CANARY), "leaked: {output}");
        }
        assert_eq!(issue.category, IssueCategory::Data);
        assert_eq!(issue.code, IssueCode::UnexpectedValue);
        assert_eq!(issue.line, LINE);
        assert!(issue.column > 0);
    }

    #[test]
    fn classifies_syntax_and_truncation() {
        let syntax = ParseIssue::from_json_error(&json_error(&format!("{{{CANARY}}}")), LINE);
        assert_eq!(syntax.category, IssueCategory::Syntax);
        assert_eq!(syntax.code, IssueCode::InvalidJson);
        let cut = ParseIssue::from_json_error(&json_error(&format!("{{\"n\":\"{CANARY}")), LINE);
        assert_eq!(cut.category, IssueCategory::Eof);
        assert_eq!(cut.code, IssueCode::TruncatedLine);
        for output in all_outputs(&syntax).into_iter().chain(all_outputs(&cut)) {
            assert!(!output.contains(CANARY), "leaked: {output}");
        }
    }

    #[test]
    fn keeps_the_column_reported_by_the_parser() {
        // The parser reports the column of the last character it read: the `e` of
        // `true`, the fourteenth character of the line.
        const COLUMN: u64 = 14;
        let issue = ParseIssue::from_json_error(&json_error("{\"n\":     true}"), LINE);
        assert_eq!(issue.column, COLUMN);
        assert_eq!(issue.line, LINE);
    }

    #[test]
    fn reports_a_read_failure_without_a_position() {
        // A read failure carries no position: the parser reports column 0.
        const NO_POSITION: u64 = 0;
        let error = serde_json::from_reader::<_, Counter>(FailingReader).expect_err("read fails");
        assert!(error.to_string().contains(CANARY));
        let issue = ParseIssue::from_json_error(&error, LINE);
        assert_eq!(issue.category, IssueCategory::Io);
        assert_eq!(issue.code, IssueCode::ReadFailed);
        assert_eq!(issue.line, LINE);
        assert_eq!(issue.column, NO_POSITION);
        for output in all_outputs(&issue) {
            assert!(!output.contains(CANARY), "leaked: {output}");
        }
    }

    #[test]
    fn serializes_with_stable_names() {
        let issue = ParseIssue::from_json_error(&json_error("{\"n\":true}"), LINE);
        let json = serde_json::to_value(issue).expect("serializable");
        assert_eq!(json["category"], "data");
        assert_eq!(json["code"], IssueCode::UnexpectedValue.as_str());
        assert_eq!(json["line"], LINE);
    }
}
