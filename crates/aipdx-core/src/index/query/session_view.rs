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
//! A page holds at most `limit` messages, and its messages count at most
//! [`PAGE_BUDGET`] bytes: [`MESSAGE_ENVELOPE`] for each message and [`BLOCK_ENVELOPE`]
//! for each block, as much as JSON takes for them besides the text that their blocks
//! show, and the bytes that JSON takes for the tool name and the text that each block
//! shows, escapes included. A block shows at most [`TOOL_NAME_MAX`] bytes of its tool
//! name and the start of its stored text that [`preview`](super::preview) cuts, both
//! cut on a character boundary, and is marked as cut when any of either is left out.
//! A message that does not fit in what is left of the budget ends the page before it,
//! unless it is the first message of the page: that one is always shown. Its blocks
//! show their tool names and texts as long as they fit in what is left; the first one
//! that does not fit shows what fits, and the blocks after it show neither. Every block
//! that the budget cuts is marked as cut. So every page moves on. The header shows at
//! most [`HEADER_TEXT_MAX`] bytes of the title and of the working directory, cut on a
//! character boundary, and is not counted.
//!
//! So a page takes at most 573 766 bytes of JSON: the budget, 49 334 bytes for a header
//! whose title and working directory are control characters only, and 144 bytes around
//! them. Only a page of one message that does not fit takes more, as each of its blocks
//! takes its envelope past the budget: with at most 4 096 blocks in a message, as the
//! index stores them (a block at a later position is an error), at most 1 008 091 bytes.
//!
//! SQLite reads the whole stored text and tool name of each block that a page reads,
//! though it hands out only the first 8 KiB and one byte of the text: the index keeps
//! at most 64 KiB of the text of a block, and does not cut tool names. A message that
//! does not fit is read no further than the block that runs past the budget, and the
//! blocks of the first message of a page after its room runs out are read without
//! their tool names and text.
//!
//! Pages are read in transactions of their own. When the index is written between two
//! pages, a message never shows twice, since its time and row id never change, though a
//! message added after another is deleted may take its row id. A message added after
//! the position of the cursor shows in a later page; one added before it, or deleted,
//! does not. A session that is gone keeps its messages and is flagged in the header;
//! one that is deleted is not found.

use rusqlite::types::{ToSql, ValueRef};
use rusqlite::{CachedStatement, Connection, Row, named_params};

use super::cursor::{MessagePosition, message_cursor, read_message_cursor};
use super::error::{Argument, QueryError};
use super::preview::{TEXT_PREFIX, cut, preview_limit, take};
use super::{MESSAGE_PAGE_MAX, page_limit};
use crate::dto::page::Page;
use crate::dto::session::{BlockKind, BlockView, MessageView, Role, SessionHeader};
use crate::dto::session::{SessionRequest, SessionView};
use crate::dto::text::ShownText;
use crate::index::scan::is_session_id;
use crate::transcript::MAX_CONTENT_BLOCKS;

/// Most bytes that the messages of a page count: 512 KiB.
const PAGE_BUDGET: usize = 512 * 1024;
/// Bytes that a message counts besides its blocks: the most that JSON takes for a
/// message without blocks, a comma after it included, as for an assistant message at
/// the lowest row id and time.
const MESSAGE_ENVELOPE: usize = 149;
/// Bytes that a block counts besides the tool name and the text it shows: the most that
/// JSON takes for a block without either, a comma after it included, as for a block of
/// redacted thinking at the last position that the index gives a block.
const BLOCK_ENVELOPE: usize = 106;
/// Most bytes shown of the tool name of a block.
const TOOL_NAME_MAX: usize = 256;
/// Most bytes shown of the title and of the working directory of a session: 4 KiB.
const HEADER_TEXT_MAX: usize = 4 * 1024;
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
/// The blocks of the message `:message` after the block at `:after`, in order, and
/// whether each has a tool name or text, or a stored text that was cut: the lengths
/// come from the header of the row, so neither the tool name nor the text is read.
const BARE_BLOCKS_SQL: &str = "SELECT block_index, kind, is_error, \
     CASE WHEN octet_length(tool_name) > 0 OR octet_length(text) > 0 THEN 1 \
     ELSE truncated END \
     FROM content_blocks WHERE message_id = :message AND block_index > :after \
     ORDER BY block_index";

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
/// within 1 to [`MESSAGE_PAGE_MAX`]. A page holds at most `limit` messages, and its
/// messages count at most 512 KiB; the module documentation says how they are counted
/// and how a page is cut.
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
    read_view(conn, request, PAGE_BUDGET)
}

/// As [`get_session`], with messages that count at most `budget` bytes on the page.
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
    let mut statement = conn.prepare(HEADER_SQL)?;
    let mut rows = statement.query(named_params! {":uuid": uuid, ":agent": agent})?;
    let row = rows.next()?.ok_or(QueryError::NotFound)?;
    let header = SessionHeader {
        id: uuid.to_owned(),
        project_id: row.get(1)?,
        cwd: header_text(row.get_ref(2)?)?,
        title: header_text(row.get_ref(3)?)?,
        first_ts: row.get(4)?,
        last_ts: row.get(5)?,
        source_gone: row.get(6)?,
    };
    Ok((row.get(0)?, header))
}

/// A title or a working directory as the header shows it: its first
/// [`HEADER_TEXT_MAX`] bytes, cut on a character boundary.
fn header_text(value: ValueRef<'_>) -> Result<Option<ShownText>, QueryError> {
    let stored = match value {
        ValueRef::Null => return Ok(None),
        ValueRef::Text(stored) => stored,
        _ => return Err(QueryError::Unexpected),
    };
    let (start, _) = cut(stored, HEADER_TEXT_MAX).ok_or(QueryError::Unexpected)?;
    Ok(Some(ShownText::new(start.to_owned())))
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

/// The page of the first `limit` of `messages`, as many of them as the budget takes,
/// with their blocks, and the cursor after the last one when more follow.
fn fill_page(
    conn: &Connection,
    session: i64,
    messages: Vec<MessageView>,
    limit: usize,
    budget: usize,
) -> Result<Page<MessageView>, QueryError> {
    let mut statement = conn.prepare_cached(BLOCKS_SQL)?;
    let mut more = messages.len() > limit;
    let mut left = budget;
    let mut items: Vec<MessageView> = Vec::with_capacity(limit);
    for mut message in messages.into_iter().take(limit) {
        let first = items.is_empty();
        let Some(used) = add_blocks(conn, &mut statement, &mut message, (left, first))? else {
            more = true;
            break;
        };
        left = left.saturating_sub(used);
        items.push(message);
    }
    let next_cursor = items
        .last()
        .filter(|_| more)
        .map(|last| message_cursor(session, position(last)));
    Ok(Page { items, next_cursor })
}

/// Gives `message` its blocks, read with `statement`, prepared from [`BLOCKS_SQL`], and
/// returns the bytes that it counts, or returns `None`, and stops reading, once they run
/// past `left`. The `first` message of a page always gets its blocks, each with as much
/// of its tool name and text as fits in `left`; once none is left, the blocks after are
/// read without either.
fn add_blocks(
    conn: &Connection,
    statement: &mut CachedStatement<'_>,
    message: &mut MessageView,
    (left, first): (usize, bool),
) -> Result<Option<usize>, QueryError> {
    let mut used = MESSAGE_ENVELOPE;
    let mut room = if first {
        left.saturating_sub(used)
    } else {
        usize::MAX
    };
    // A few kilobytes, so the conversion holds.
    let prefix = i64::try_from(TEXT_PREFIX).map_err(|_| QueryError::Unexpected)?;
    let mut rows = statement.query(named_params! {":message": message.id, ":prefix": prefix})?;
    while first || used <= left {
        let Some(row) = rows.next()? else {
            return Ok(Some(used));
        };
        let (block, bytes) = read_block(row, &mut room)?;
        used += bytes;
        let after = block.index;
        message.blocks.push(block);
        if room == 0 {
            drop(rows);
            let shown = message.blocks.len();
            add_bare_blocks(conn, message, after)?;
            return Ok(Some(used + (message.blocks.len() - shown) * BLOCK_ENVELOPE));
        }
    }
    Ok(None)
}

/// Gives `message` its blocks after the block at `after` without their tool names and
/// text, which are not read; each is marked as cut when it has either, or when its
/// stored text was cut.
fn add_bare_blocks(
    conn: &Connection,
    message: &mut MessageView,
    after: u32,
) -> Result<(), QueryError> {
    let mut statement = conn.prepare_cached(BARE_BLOCKS_SQL)?;
    let mut rows = statement.query(named_params! {":message": message.id, ":after": after})?;
    while let Some(row) = rows.next()? {
        message.blocks.push(BlockView {
            index: block_index(row.get(0)?)?,
            kind: block_kind(row.get_ref(1)?)?,
            text: None,
            truncated: row.get(3)?,
            tool_name: None,
            is_error: row.get(2)?,
        });
    }
    Ok(())
}

/// A block as its row holds it, with as much of its tool name and of the preview of its
/// text as fits in `room` bytes, which it takes them from, and the bytes it counts.
fn read_block(row: &Row<'_>, room: &mut usize) -> Result<(BlockView, usize), QueryError> {
    let index = block_index(row.get(0)?)?;
    let kind = block_kind(row.get_ref(1)?)?;
    *room = room.saturating_sub(BLOCK_ENVELOPE);
    let (tool_name, name_cut, name_bytes) = shown_part(row.get_ref(2)?, TOOL_NAME_MAX, room)?;
    let (text, text_cut, text_bytes) = shown_part(row.get_ref(4)?, preview_limit(kind), room)?;
    let block = BlockView {
        index,
        kind,
        text,
        truncated: row.get::<_, bool>(5)? || name_cut || text_cut,
        tool_name,
        is_error: row.get(3)?,
    };
    Ok((block, BLOCK_ENVELOPE + name_bytes + text_bytes))
}

/// What a block shows of a stored text or tool name: its first `most` bytes, and of
/// those as many as fit in `room` bytes of JSON, which they are taken from; `None` when
/// that is empty. Also whether any of it is left out, and the bytes of JSON it takes.
fn shown_part(
    value: ValueRef<'_>,
    most: usize,
    room: &mut usize,
) -> Result<(Option<ShownText>, bool, usize), QueryError> {
    let stored = match value {
        ValueRef::Null => return Ok((None, false, 0)),
        ValueRef::Text(stored) | ValueRef::Blob(stored) => stored,
        _ => return Err(QueryError::Unexpected),
    };
    let (start, cut_to_most) = cut(stored, most).ok_or(QueryError::Unexpected)?;
    let (kept, cut_to_room, bytes) = take(start, room);
    let shown = (!kept.is_empty()).then(|| ShownText::new(kept.to_owned()));
    Ok((shown, cut_to_most || cut_to_room, bytes))
}

/// The position of a block, which the index keeps below [`MAX_CONTENT_BLOCKS`].
fn block_index(stored: i64) -> Result<u32, QueryError> {
    usize::try_from(stored)
        .ok()
        .filter(|index| *index < MAX_CONTENT_BLOCKS)
        .and_then(|index| u32::try_from(index).ok())
        .ok_or(QueryError::Unexpected)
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
