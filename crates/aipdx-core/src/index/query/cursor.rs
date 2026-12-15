//! The cursors of the session list and of the messages of a session: where the next
//! page starts, bound to the list it belongs to.
//!
//! A cursor is ASCII text of whole numbers in decimal, so it holds no text, path or id
//! of a transcript. A cursor of the session list is `S1.<project>.<root>.T.<last_ts>.<id>`
//! after a session with a time and `S1.<project>.<root>.N.<id>` after one without,
//! where `_` stands for a filter that is not set and `id` is the row id of the session.
//! A cursor of the messages of a session is `M1.<session>.T.<ts>.<id>` after a message
//! with a time and `M1.<session>.N.<id>` after one without, where `session` is the row
//! id of the session and `id` that of the message. Reading is strict: every cursor has
//! one way to be written, and any other text is refused, so that no two cursors name
//! one position.

use std::str::Split;

use super::error::QueryError;
use crate::dto::page::Cursor;

/// Longest cursor read, in bytes; the longest written has 88, a cursor of the session
/// list, and the longest of the messages has 67, so a longer text is no cursor anyway,
/// and the limit only spares reading it through.
const CURSOR_MAX_LEN: usize = 96;
/// Names the session list and the version of its cursor.
const SESSION_LIST_TAG: &str = "S1";
/// Names the messages of a session and the version of their cursor.
const MESSAGES_TAG: &str = "M1";
/// Marks the position after a session or a message with a time.
const TIMED_TAG: &str = "T";
/// Marks the position after a session or a message without a time.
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

/// A position in the messages of a session: the messages go on after it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum MessagePosition {
    /// After the message without a time with this row id; every message without a time
    /// comes before those with one.
    Untimed { id: i64 },
    /// After the message with this time and row id.
    Timed { ts: i64, id: i64 },
}

/// The cursor of the position `position` in the list of `filter`.
pub(crate) fn session_cursor(filter: SessionFilter, position: SessionPosition) -> Cursor {
    let project = filter_part(filter.project);
    let root = filter_part(filter.root);
    let place = match position {
        SessionPosition::Timed { last_ts, id } => place_part(Some(last_ts), id),
        SessionPosition::Untimed { id } => place_part(None, id),
    };
    Cursor::new(format!("{SESSION_LIST_TAG}.{project}.{root}.{place}"))
}

/// The cursor of the position `position` in the messages of the session with the row id
/// `session`.
pub(crate) fn message_cursor(session: i64, position: MessagePosition) -> Cursor {
    let place = match position {
        MessagePosition::Timed { ts, id } => place_part(Some(ts), id),
        MessagePosition::Untimed { id } => place_part(None, id),
    };
    Cursor::new(format!("{MESSAGES_TAG}.{session}.{place}"))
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

/// The position that `cursor` names in the messages of the session with the row id
/// `session`.
///
/// # Errors
/// [`QueryError::InvalidCursor`] when the cursor is not one that [`message_cursor`]
/// writes, or was written for another session.
pub(crate) fn read_message_cursor(
    cursor: &Cursor,
    session: i64,
) -> Result<MessagePosition, QueryError> {
    match parse_message(cursor.as_str()) {
        Some((written_for, position)) if written_for == session => Ok(position),
        Some(_) | None => Err(QueryError::InvalidCursor),
    }
}

/// The filter and the position of a cursor, or `None` when `text` is not written as
/// [`session_cursor`] writes it.
fn parse(text: &str) -> Option<(SessionFilter, SessionPosition)> {
    let mut parts = parts_after(text, SESSION_LIST_TAG)?;
    let filter = SessionFilter {
        project: filter_value(parts.next()?)?,
        root: filter_value(parts.next()?)?,
    };
    let position = match place(parts)? {
        (Some(last_ts), id) => SessionPosition::Timed { last_ts, id },
        (None, id) => SessionPosition::Untimed { id },
    };
    Some((filter, position))
}

/// The session row id and the position of a cursor, or `None` when `text` is not
/// written as [`message_cursor`] writes it.
fn parse_message(text: &str) -> Option<(i64, MessagePosition)> {
    let mut parts = parts_after(text, MESSAGES_TAG)?;
    let session = number(parts.next()?)?;
    let position = match place(parts)? {
        (Some(ts), id) => MessagePosition::Timed { ts, id },
        (None, id) => MessagePosition::Untimed { id },
    };
    Some((session, position))
}

/// The parts of `text` after its first one, when `text` is ASCII, no longer than a
/// cursor is read, and its first part is `tag`.
fn parts_after<'a>(text: &'a str, tag: &str) -> Option<Split<'a, char>> {
    if text.len() > CURSOR_MAX_LEN || !text.is_ascii() {
        return None;
    }
    let mut parts = text.split(SEPARATOR);
    (parts.next()? == tag).then_some(parts)
}

/// The parts of a cursor that write a position: the time, when the row at the position
/// has one, and the row id.
fn place_part(time: Option<i64>, id: i64) -> String {
    match time {
        Some(time) => format!("{TIMED_TAG}{SEPARATOR}{time}{SEPARATOR}{id}"),
        None => format!("{UNTIMED_TAG}{SEPARATOR}{id}"),
    }
}

/// The time and the row id that the last parts of a cursor write, when they are all
/// that is left of it.
fn place(mut parts: Split<'_, char>) -> Option<(Option<i64>, i64)> {
    let time = match parts.next()? {
        TIMED_TAG => Some(number(parts.next()?)?),
        UNTIMED_TAG => None,
        _ => return None,
    };
    let id = number(parts.next()?)?;
    parts.next().is_none().then_some((time, id))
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
