//! The cursor of the session list: where the next page starts, bound to the filter of
//! the list it belongs to.
//!
//! A cursor is ASCII text of whole numbers in decimal, so it holds no text, path or id
//! of a transcript: `S1.<project>.<root>.T.<last_ts>.<id>` after a session with a
//! time and `S1.<project>.<root>.N.<id>` after one without, where `_` stands for a
//! filter that is not set and `id` is the row id of the session. Reading is strict:
//! every cursor has one way to be written, and any other text is refused, so that no
//! two cursors name one position.

use super::error::QueryError;
use crate::dto::page::Cursor;

/// Longest cursor read, in bytes; the longest written has 88, so a longer text is no
/// cursor anyway, and the limit only spares reading it through.
const CURSOR_MAX_LEN: usize = 96;
/// Names the list and the version of its cursor.
const SESSION_LIST_TAG: &str = "S1";
/// Marks the position after a session with a time.
const TIMED_TAG: &str = "T";
/// Marks the position after a session without a time.
const UNTIMED_TAG: &str = "N";
/// Stands for a filter that is not set.
const NO_FILTER: &str = "_";
/// Separates the parts of a cursor.
const SEPARATOR: char = '.';

/// The filter of a session list.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct SessionFilter {
    /// Keeps the sessions of this project only.
    pub(crate) project: Option<i64>,
    /// Keeps the sessions under this root only.
    pub(crate) root: Option<i64>,
}

/// A position in the session list: the list goes on after it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SessionPosition {
    /// After the session with this latest time and row id; every session with a time
    /// comes before those without one.
    Timed { last_ts: i64, id: i64 },
    /// After the session without a time with this row id.
    Untimed { id: i64 },
}

/// The cursor of the position `position` in the list of `filter`.
pub(crate) fn session_cursor(filter: SessionFilter, position: SessionPosition) -> Cursor {
    let project = filter_part(filter.project);
    let root = filter_part(filter.root);
    let text = match position {
        SessionPosition::Timed { last_ts, id } => {
            format!("{SESSION_LIST_TAG}.{project}.{root}.{TIMED_TAG}.{last_ts}.{id}")
        }
        SessionPosition::Untimed { id } => {
            format!("{SESSION_LIST_TAG}.{project}.{root}.{UNTIMED_TAG}.{id}")
        }
    };
    Cursor::new(text)
}

/// The position that `cursor` names in the list of `filter`.
///
/// # Errors
/// [`QueryError::InvalidCursor`] when the cursor is not one that [`session_cursor`]
/// writes, or was written for another filter.
pub(crate) fn read_session_cursor(
    cursor: &Cursor,
    filter: SessionFilter,
) -> Result<SessionPosition, QueryError> {
    match parse(cursor.as_str()) {
        Some((written_for, position)) if written_for == filter => Ok(position),
        Some(_) | None => Err(QueryError::InvalidCursor),
    }
}

/// The filter and the position of a cursor, or `None` when `text` is not written as
/// [`session_cursor`] writes it.
fn parse(text: &str) -> Option<(SessionFilter, SessionPosition)> {
    if text.len() > CURSOR_MAX_LEN || !text.is_ascii() {
        return None;
    }
    let mut parts = text.split(SEPARATOR);
    if parts.next()? != SESSION_LIST_TAG {
        return None;
    }
    let filter = SessionFilter {
        project: filter_value(parts.next()?)?,
        root: filter_value(parts.next()?)?,
    };
    let position = match parts.next()? {
        TIMED_TAG => SessionPosition::Timed {
            last_ts: number(parts.next()?)?,
            id: number(parts.next()?)?,
        },
        UNTIMED_TAG => SessionPosition::Untimed {
            id: number(parts.next()?)?,
        },
        _ => return None,
    };
    parts.next().is_none().then_some((filter, position))
}

/// The part of a cursor that writes a filter.
fn filter_part(value: Option<i64>) -> String {
    value.map_or_else(|| NO_FILTER.to_owned(), |value| value.to_string())
}

/// The filter that a part of a cursor writes.
fn filter_value(part: &str) -> Option<Option<i64>> {
    if part == NO_FILTER {
        return Some(None);
    }
    number(part).map(Some)
}

/// The whole number that `part` writes, when it is written the one way this module
/// writes it: no sign but a leading `-`, no leading zero and no white space.
fn number(part: &str) -> Option<i64> {
    let value: i64 = part.parse().ok()?;
    (value.to_string() == part).then_some(value)
}

#[cfg(test)]
mod tests;
