//! The view of one session: its header and its messages as plain text, oldest first, in
//! pages that a cursor continues.
//!
//! The messages are the `user` and `assistant` lines of the transcript; title records
//! are left out. Each message comes with its flags, so the lines that Claude Code added
//! are in the view too, and the blocks of each message come in their order. Messages
//! without a time come first, by row id, which is the order of their lines in the file;
//! then those with a time, by time and then by row id. As in the session list, each part
//! is read with a query of its own along the index of the messages of a session, from
//! its first message without a bound.
//!
//! A page holds at most `limit` messages and at most [`PAGE_TEXT_BUDGET`] bytes of block
//! text, tool names not counted. Each block shows the start of its stored text, as
//! [`preview`](super::preview) cuts it, and is marked as cut when any of it is left out.
//! A message whose text does not fit in what is left of the budget ends the page before
//! it, unless it is the first message of the page: that one is always shown. Its blocks
//! show their previews until one does not fit in what is left; that block shows what
//! fits, cut on a character boundary, and the blocks after it show no text. Every block
//! that the budget cuts is marked as cut. So every page moves on, and none holds more
//! text than the budget.
//! Only the first bytes of each stored text are read, and a message that does not fit
//! is read no further, so a page takes little more memory than it returns.
//!
//! Pages are read in transactions of their own. When the index is written between two
//! pages, a message never shows twice, since its time and row id never change, though a
//! message added after another is deleted may take its row id. A message added after
//! the position of the cursor shows in a later page; one added before it, or deleted,
//! does not. A session that is gone keeps its messages and is flagged in the header;
//! one that is deleted is not found.

use rusqlite::types::{ToSql, ValueRef};
use rusqlite::{CachedStatement, Connection, OptionalExtension, Row, named_params};

use super::cursor::{MessagePosition, message_cursor, read_message_cursor};
use super::error::{Argument, QueryError};
use super::preview::{TEXT_PREFIX, cut, preview_limit};
use super::{MESSAGE_PAGE_MAX, page_limit};
use crate::dto::page::Page;
use crate::dto::session::{BlockKind, BlockView, MessageView, Role, SessionHeader};
use crate::dto::session::{SessionRequest, SessionView};
use crate::dto::text::ShownText;
use crate::index::scan::is_session_id;

/// Most bytes of block text on a page: 512 KiB.
const PAGE_TEXT_BUDGET: usize = 512 * 1024;
/// Longest subagent id, in bytes.
const AGENT_ID_MAX_LEN: usize = 64;
/// The characters besides ASCII letters and digits that a subagent id may hold.
const AGENT_ID_PUNCTUATION: &[u8] = b"_-";

/// The session with the session id `:uuid` and the subagent id `:agent`, empty for the
/// main conversation.
const HEADER_SQL: &str = "SELECT id, project_id, cwd, title, first_ts, last_ts, source_gone \
     FROM sessions WHERE session_uuid = :uuid AND agent_id = :agent";
/// Messages of the session `:session` without a time, from the first.
const UNTIMED_FIRST_SQL: &str = "SELECT id, role, ts, is_sidechain, is_meta, \
     is_compact_summary FROM messages \
     WHERE session_id = :session AND ts IS NULL AND type IN ('user', 'assistant') \
     ORDER BY id LIMIT :limit";
/// As [`UNTIMED_FIRST_SQL`], after the message with the row id `:id`.
const UNTIMED_SQL: &str = "SELECT id, role, ts, is_sidechain, is_meta, is_compact_summary \
     FROM messages \
     WHERE session_id = :session AND ts IS NULL AND id > :id \
     AND type IN ('user', 'assistant') \
     ORDER BY id LIMIT :limit";
/// Messages of the session `:session` with a time, from the first.
const TIMED_FIRST_SQL: &str = "SELECT id, role, ts, is_sidechain, is_meta, is_compact_summary \
     FROM messages \
     WHERE session_id = :session AND ts IS NOT NULL AND type IN ('user', 'assistant') \
     ORDER BY ts, id LIMIT :limit";
/// As [`TIMED_FIRST_SQL`], after the message at `(:ts, :id)`.
const TIMED_SQL: &str = "SELECT id, role, ts, is_sidechain, is_meta, is_compact_summary \
     FROM messages \
     WHERE session_id = :session AND (ts, id) > (:ts, :id) AND type IN ('user', 'assistant') \
     ORDER BY ts, id LIMIT :limit";
/// The blocks of the message `:message`, in order, with the first `:prefix` bytes of
/// their stored text.
const BLOCKS_SQL: &str = "SELECT block_index, kind, tool_name, is_error, \
     substr(CAST(text AS BLOB), 1, :prefix), truncated \
     FROM content_blocks WHERE message_id = :message ORDER BY block_index";

/// Where reading a part of the messages starts.
#[derive(Clone, Copy)]
enum PartStart {
    /// At the first message without a time, as the first page does.
    UntimedFirst,
    /// At the first message with a time, once those without one are read.
    TimedFirst,
    /// After the message at this position, in the part that the position is in.
    After(MessagePosition),
}

/// The header of a session and a page of its messages, oldest first.
///
/// `id` must be a session id as in the name of a transcript file, and `agent_id`, when
/// it is set and not empty, at most 64 ASCII letters, digits, `_` and `-`; the main
/// conversation of the session is read when it is not set or empty. `limit` must be
/// within 1 to [`MESSAGE_PAGE_MAX`]. A page holds at most `limit` messages and at most
/// 512 KiB of block text; the module documentation says how a page is cut.
///
/// Reads in one transaction of `conn`, which must have none open.
///
/// # Errors
/// Checked in this order: [`QueryError::InvalidArgument`] when `limit`, `id` or
/// `agent_id` is not as above, [`QueryError::NotFound`] when the index has no such
/// session, [`QueryError::InvalidCursor`] when the cursor is malformed or belongs to
/// another session; [`QueryError::Database`] when SQLite fails, and
/// [`QueryError::Unexpected`] when the index holds a role, a kind, a block position or
/// a text that a message cannot have.
pub fn get_session(conn: &Connection, request: &SessionRequest) -> Result<SessionView, QueryError> {
    read_view(conn, request, PAGE_TEXT_BUDGET)
}

/// As [`get_session`], with at most `budget` bytes of block text on the page.
fn read_view(
    conn: &Connection,
    request: &SessionRequest,
    budget: usize,
) -> Result<SessionView, QueryError> {
    let limit = page_limit(request.limit, MESSAGE_PAGE_MAX)?;
    let agent = checked_agent(request)?;
    let tx = conn.unchecked_transaction()?;
    let (session, header) = read_header(&tx, &request.id, agent)?;
    let start = match &request.cursor {
        Some(cursor) => PartStart::After(read_message_cursor(cursor, session)?),
        None => PartStart::UntimedFirst,
    };
    let messages = read_messages(&tx, session, start, limit + 1)?;
    let page = fill_page(&tx, session, messages, limit, budget)?;
    Ok(SessionView { header, page })
}

/// The subagent id of the request, empty for the main conversation, once it and the
/// session id are found well formed.
fn checked_agent(request: &SessionRequest) -> Result<&str, QueryError> {
    if !is_session_id(request.id.as_bytes()) {
        return Err(QueryError::InvalidArgument(Argument::SessionId));
    }
    let agent = request.agent_id.as_deref().unwrap_or_default();
    let allowed = |byte: u8| byte.is_ascii_alphanumeric() || AGENT_ID_PUNCTUATION.contains(&byte);
    if agent.len() > AGENT_ID_MAX_LEN || !agent.bytes().all(allowed) {
        return Err(QueryError::InvalidArgument(Argument::AgentId));
    }
    Ok(agent)
}

/// The row id and the header of the session.
fn read_header(
    conn: &Connection,
    uuid: &str,
    agent: &str,
) -> Result<(i64, SessionHeader), QueryError> {
    let params = named_params! {":uuid": uuid, ":agent": agent};
    let found = conn.query_row(HEADER_SQL, params, |row| {
        Ok((
            row.get(0)?,
            SessionHeader {
                id: uuid.to_owned(),
                project_id: row.get(1)?,
                cwd: row.get::<_, Option<String>>(2)?.map(ShownText::new),
                title: row.get::<_, Option<String>>(3)?.map(ShownText::new),
                first_ts: row.get(4)?,
                last_ts: row.get(5)?,
                source_gone: row.get(6)?,
            },
        ))
    });
    found.optional()?.ok_or(QueryError::NotFound)
}

/// Up to `wanted` messages after `start`, without their blocks: those without a time
/// first, then those with one.
fn read_messages(
    conn: &Connection,
    session: i64,
    start: PartStart,
    wanted: usize,
) -> Result<Vec<MessageView>, QueryError> {
    let mut messages = Vec::with_capacity(wanted);
    let timed_start = match start {
        PartStart::UntimedFirst | PartStart::After(MessagePosition::Untimed { .. }) => {
            read_part(conn, session, start, wanted, &mut messages)?;
            PartStart::TimedFirst
        }
        PartStart::TimedFirst | PartStart::After(MessagePosition::Timed { .. }) => start,
    };
    if messages.len() < wanted {
        let left = wanted - messages.len();
        read_part(conn, session, timed_start, left, &mut messages)?;
    }
    Ok(messages)
}

/// Adds up to `wanted` messages from `start` of the part that `start` is in: those
/// without a time or those with one.
fn read_part(
    conn: &Connection,
    session: i64,
    start: PartStart,
    wanted: usize,
    messages: &mut Vec<MessageView>,
) -> Result<(), QueryError> {
    let (sql, ts, id) = match start {
        PartStart::UntimedFirst => (UNTIMED_FIRST_SQL, None, None),
        PartStart::TimedFirst => (TIMED_FIRST_SQL, None, None),
        PartStart::After(MessagePosition::Untimed { id }) => (UNTIMED_SQL, None, Some(id)),
        PartStart::After(MessagePosition::Timed { ts, id }) => (TIMED_SQL, Some(ts), Some(id)),
    };
    // At most one more than the largest page, so the conversion holds.
    let limit = i64::try_from(wanted).map_err(|_| QueryError::Unexpected)?;
    let mut params: Vec<(&str, &dyn ToSql)> = vec![(":session", &session), (":limit", &limit)];
    if let Some(ts) = &ts {
        params.push((":ts", ts));
    }
    if let Some(id) = &id {
        params.push((":id", id));
    }
    let mut statement = conn.prepare(sql)?;
    let mut rows = statement.query(params.as_slice())?;
    while let Some(row) = rows.next()? {
        messages.push(read_message(row)?);
    }
    Ok(())
}

/// A message as its row holds it, without its blocks.
fn read_message(row: &Row<'_>) -> Result<MessageView, QueryError> {
    let role = match row.get_ref(1)? {
        ValueRef::Text(b"user") => Role::User,
        ValueRef::Text(b"assistant") => Role::Assistant,
        _ => return Err(QueryError::Unexpected),
    };
    Ok(MessageView {
        id: row.get(0)?,
        role,
        ts: row.get(2)?,
        is_sidechain: row.get(3)?,
        is_meta: row.get(4)?,
        is_compact_summary: row.get(5)?,
        blocks: Vec::new(),
    })
}

/// The page of the first `limit` of `messages`, as many of them as the text budget
/// takes, with their blocks, and the cursor after the last one when more follow.
fn fill_page(
    conn: &Connection,
    session: i64,
    messages: Vec<MessageView>,
    limit: usize,
    budget: usize,
) -> Result<Page<MessageView>, QueryError> {
    let mut statement = conn.prepare_cached(BLOCKS_SQL)?;
    // A few kilobytes, so the conversion holds.
    let prefix = i64::try_from(TEXT_PREFIX).map_err(|_| QueryError::Unexpected)?;
    let mut more = messages.len() > limit;
    let mut left = budget;
    let mut items: Vec<MessageView> = Vec::with_capacity(limit);
    for mut message in messages.into_iter().take(limit) {
        let first = items.is_empty();
        let Some(used) = add_blocks(&mut statement, prefix, &mut message, (left, first))? else {
            more = true;
            break;
        };
        left -= used;
        items.push(message);
    }
    let next_cursor = items
        .last()
        .filter(|_| more)
        .map(|last| message_cursor(session, position(last)));
    Ok(Page { items, next_cursor })
}

/// Gives `message` its blocks, with the first `prefix` bytes of their stored text read,
/// and returns the bytes of their text, or returns `None`, and stops reading, once
/// their text runs past `left` bytes. The `first` message of a page always gets its
/// blocks, each cut to what is left of `left`.
fn add_blocks(
    statement: &mut CachedStatement<'_>,
    prefix: i64,
    message: &mut MessageView,
    (left, first): (usize, bool),
) -> Result<Option<usize>, QueryError> {
    let params = named_params! {":message": message.id, ":prefix": prefix};
    let mut rows = statement.query(params)?;
    let mut room = if first { left } else { usize::MAX };
    let mut used = 0;
    while let Some(row) = rows.next()? {
        let (block, bytes, ran_out) = read_block(row, room)?;
        used += bytes;
        if used > left {
            return Ok(None);
        }
        if first {
            room = if ran_out { 0 } else { room - bytes };
        }
        message.blocks.push(block);
    }
    Ok(Some(used))
}

/// A block as its row holds it, its text cut to its preview and to `room` bytes, the
/// bytes of the text kept, and whether `room` cut the text, which leaves no room for
/// the blocks after it.
fn read_block(row: &Row<'_>, room: usize) -> Result<(BlockView, usize, bool), QueryError> {
    let index = u32::try_from(row.get::<_, i64>(0)?).map_err(|_| QueryError::Unexpected)?;
    let kind = block_kind(row.get_ref(1)?)?;
    let preview = preview_limit(kind);
    let (text, cut_short) = match row.get_ref(4)? {
        ValueRef::Null => ("", false),
        ValueRef::Blob(stored) => cut(stored, preview.min(room)).ok_or(QueryError::Unexpected)?,
        _ => return Err(QueryError::Unexpected),
    };
    let block = BlockView {
        index,
        kind,
        text: (!text.is_empty()).then(|| ShownText::new(text.to_owned())),
        truncated: row.get::<_, bool>(5)? || cut_short,
        tool_name: row.get::<_, Option<String>>(2)?.map(ShownText::new),
        is_error: row.get(3)?,
    };
    Ok((block, text.len(), cut_short && room <= preview))
}

/// The kind that the `kind` column names.
fn block_kind(name: ValueRef<'_>) -> Result<BlockKind, QueryError> {
    Ok(match name {
        ValueRef::Text(b"text") => BlockKind::Text,
        ValueRef::Text(b"tool_use") => BlockKind::ToolUse,
        ValueRef::Text(b"tool_result") => BlockKind::ToolResult,
        ValueRef::Text(b"thinking") => BlockKind::Thinking,
        ValueRef::Text(b"redacted_thinking") => BlockKind::RedactedThinking,
        ValueRef::Text(b"image") => BlockKind::Image,
        ValueRef::Text(b"document") => BlockKind::Document,
        ValueRef::Text(b"title") => BlockKind::Title,
        ValueRef::Text(b"other") => BlockKind::Other,
        _ => return Err(QueryError::Unexpected),
    })
}

/// The position after `message`.
const fn position(message: &MessageView) -> MessagePosition {
    match message.ts {
        Some(ts) => MessagePosition::Timed { ts, id: message.id },
        None => MessagePosition::Untimed { id: message.id },
    }
}

#[cfg(test)]
mod tests;
