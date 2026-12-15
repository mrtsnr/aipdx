use std::collections::{BTreeMap, BTreeSet};

use rusqlite::hooks::AuthAction;
use rusqlite::types::ToSql;
use rusqlite::{Connection, OpenFlags, named_params, params};
use serde::Serialize;
use serde_json::json;

use super::{
    BARE_BLOCKS_SQL, BLOCK_ENVELOPE, BLOCKS_SQL, HEADER_SQL, HEADER_TEXT_MAX, MESSAGE_ENVELOPE,
    PAGE_BUDGET, TIMED_FIRST_SQL, TIMED_SQL, TOOL_NAME_MAX, UNTIMED_FIRST_SQL, UNTIMED_SQL,
    add_blocks, get_session, read_view,
};
use crate::dto::page::{Cursor, Page};
use crate::dto::session::{
    BlockKind, BlockView, MessageView, Role, SessionHeader, SessionRequest, SessionView,
};
use crate::dto::text::ShownText;
use crate::index::migrate::migrate;
use crate::index::query::preview::TEXT_PREFIX;
use crate::index::query::tests::{NewSession, TestIndex, query_plan, write_while_preparing};
use crate::index::query::{Argument, MESSAGE_PAGE_MAX, QueryError};
use crate::testutil::random::SplitMix64;
use crate::transcript::MAX_CONTENT_BLOCKS;

/// Stands for transcript text and paths in a test that checks where they go.
const CANARY: &str = "canary-3be9";
/// A subagent id.
const AGENT: &str = "agent-1";
/// A session id that no test index holds.
const UNKNOWN_ID: &str = "ffffffff-ffff-4fff-8fff-ffffffffffff";
/// Bytes of a text block that its preview shows whole: 8 KiB.
const TEXT_PREVIEW: usize = 8 * 1024;
/// Bytes of a tool result that its preview shows whole: 2 KiB.
const RESULT_PREVIEW: usize = 2 * 1024;
/// Bytes of a tool call input that its preview shows whole: 4 KiB.
const INPUT_PREVIEW: usize = 4 * 1024;
/// More pages than any session of these tests has.
const MOST_PAGES: usize = 10_000;
/// Bytes of JSON of a page besides its header and the messages in its list: the frame
/// of the view, with a cursor of the most bytes that a cursor holds.
const PAGE_FRAME: usize = 144;
/// Most bytes that a cursor holds.
const CURSOR_MAX_LEN: usize = 96;
/// Most bytes of JSON of a header: a title and a working directory of control
/// characters only, cut to their limit.
const HEADER_JSON_MAX: usize = 49_334;
/// Most bytes of JSON of a page, as the documentation of the view gives it.
const PAGE_JSON_MAX: usize = 573_766;
/// Most bytes of JSON of a page of one message that does not fit, as the documentation
/// of the view gives it.
const ONE_MESSAGE_PAGE_JSON_MAX: usize = 1_008_091;

const ROOT_COUNT_SQL: &str = "SELECT count(*) FROM sources";
const ADD_AGENT_SESSION_SQL: &str = "INSERT INTO sessions (session_uuid, agent_id, file_id) \
     VALUES (?1, ?2, ?3) RETURNING id";
/// Adds a message after the last line of its file.
const ADD_MESSAGE_SQL: &str = "INSERT INTO messages (id, session_id, file_id, line_no, \
     byte_offset, byte_len, type, role, is_sidechain, is_meta, is_compact_summary, ts) \
     VALUES (?1, ?2, ?3, 1, \
     (SELECT coalesce(max(byte_offset) + 1, 0) FROM messages WHERE file_id = ?3), \
     1, ?4, ?5, ?6, ?7, ?8, ?9) RETURNING id";
const ADD_BLOCK_SQL: &str = "INSERT INTO content_blocks (message_id, block_index, kind, \
     session_id, tool_name, is_error, text, truncated) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)";
/// Stores bytes that are not UTF-8 as the text of a block.
const RAW_TEXT_SQL: &str =
    "UPDATE content_blocks SET text = CAST(?3 AS TEXT) WHERE message_id = ?1 AND block_index = ?2";
const DELETE_MESSAGE_SQL: &str = "DELETE FROM messages WHERE id = ?1";
const DELETE_SESSION_SQL: &str = "DELETE FROM sessions WHERE id = ?1";
const GONE_SQL: &str = "UPDATE sessions SET source_gone = 1 WHERE id = ?1";
/// Write a random session in one transaction.
const BEGIN_SQL: &str = "BEGIN";
const COMMIT_SQL: &str = "COMMIT";

/// A session of a test index, with a transcript file of its own.
#[derive(Clone)]
struct TestSession {
    row: i64,
    uuid: String,
    file: i64,
}

/// A message row to add; the default is a user message without a time or flags.
#[derive(Clone, Debug)]
struct NewMessage {
    /// Row id to give it; a new one when `None`.
    id: Option<i64>,
    /// The `type` column.
    kind: &'static str,
    role: Option<&'static str>,
    ts: Option<i64>,
    is_sidechain: bool,
    is_meta: bool,
    is_compact_summary: bool,
    blocks: Vec<NewBlock>,
}

impl Default for NewMessage {
    fn default() -> Self {
        Self {
            id: None,
            kind: "user",
            role: Some("user"),
            ts: None,
            is_sidechain: false,
            is_meta: false,
            is_compact_summary: false,
            blocks: Vec::new(),
        }
    }
}

/// A block row to add; the default is a text block without text.
#[derive(Clone, Debug)]
struct NewBlock {
    kind: &'static str,
    text: Option<String>,
    truncated: bool,
    tool_name: Option<String>,
    is_error: Option<bool>,
}

impl Default for NewBlock {
    fn default() -> Self {
        Self {
            kind: "text",
            text: None,
            truncated: false,
            tool_name: None,
            is_error: None,
        }
    }
}

/// A text block of `text`.
fn text(text: &str) -> NewBlock {
    NewBlock {
        text: Some(text.to_owned()),
        ..NewBlock::default()
    }
}

/// A block of `kind` with `text`.
fn block(kind: &'static str, text: &str) -> NewBlock {
    NewBlock {
        kind,
        ..self::text(text)
    }
}

/// A user message at `ts` with the blocks given.
fn message(ts: Option<i64>, blocks: Vec<NewBlock>) -> NewMessage {
    NewMessage {
        ts,
        blocks,
        ..NewMessage::default()
    }
}

/// Adds a main session as given, with a root and a file of its own.
fn add_session(index: &mut TestIndex, session: NewSession) -> TestSession {
    let roots: i64 = index
        .writer()
        .query_row(ROOT_COUNT_SQL, [], |row| row.get(0))
        .expect("count the roots");
    let root = index.add_root(&format!("/roots/{roots}"));
    let file = index.add_file(root);
    let row = index.add_session(&NewSession {
        file_id: Some(file),
        ..session
    });
    TestSession {
        row,
        uuid: index.uuid(row),
        file,
    }
}

/// Adds a main session without project, text or time.
fn bare_session(index: &mut TestIndex) -> TestSession {
    add_session(index, NewSession::default())
}

/// Adds the subagent session `agent` to the session `main`.
fn add_agent_session(index: &mut TestIndex, main: &TestSession, agent: &str) -> TestSession {
    let row = index
        .writer()
        .query_row(
            ADD_AGENT_SESSION_SQL,
            params![main.uuid, agent, main.file],
            |row| row.get(0),
        )
        .expect("add a subagent session");
    TestSession {
        row,
        ..main.clone()
    }
}

/// Adds `message` with its blocks to `session` and returns its row id.
fn add_message(index: &mut TestIndex, session: &TestSession, message: &NewMessage) -> i64 {
    let conn = index.writer();
    let id: i64 = conn
        .prepare_cached(ADD_MESSAGE_SQL)
        .expect("prepare")
        .query_row(
            params![
                message.id,
                session.row,
                session.file,
                message.kind,
                message.role,
                message.is_sidechain,
                message.is_meta,
                message.is_compact_summary,
                message.ts,
            ],
            |row| row.get(0),
        )
        .expect("add a message");
    let mut add = conn.prepare_cached(ADD_BLOCK_SQL).expect("prepare");
    for (index, block) in (0_i64..).zip(&message.blocks) {
        add.execute(params![
            id,
            index,
            block.kind,
            session.row,
            block.tool_name,
            block.is_error,
            block.text,
            block.truncated,
        ])
        .expect("add a block");
    }
    id
}

/// Adds the messages given to `session` and returns their row ids.
fn add_messages(index: &mut TestIndex, session: &TestSession, messages: &[NewMessage]) -> Vec<i64> {
    messages
        .iter()
        .map(|message| add_message(index, session, message))
        .collect()
}

fn request(id: &str, cursor: Option<Cursor>, limit: u32) -> SessionRequest {
    SessionRequest {
        id: id.to_owned(),
        agent_id: None,
        cursor,
        limit,
    }
}

/// A page of the view through a reader of the pool, with at most `budget` bytes of
/// text; checks that no transaction is left open.
fn view_within(
    index: &TestIndex,
    request: &SessionRequest,
    budget: usize,
) -> Result<SessionView, QueryError> {
    let reader = index.reader();
    let view = read_view(reader.connection(), request, budget);
    assert!(
        reader.connection().is_autocommit(),
        "a transaction was left open"
    );
    view
}

/// A page of the view through [`get_session`], as the application reads it.
fn view(index: &TestIndex, request: &SessionRequest) -> Result<SessionView, QueryError> {
    let reader = index.reader();
    let view = get_session(reader.connection(), request);
    assert!(
        reader.connection().is_autocommit(),
        "a transaction was left open"
    );
    view
}

/// Every page of the view of the session `uuid`, read with `limit` and `budget`;
/// checks that every page but the first holds a message, that only the last one has no
/// cursor, and that the header is the same on every page.
fn pages(index: &TestIndex, uuid: &str, limit: u32, budget: usize) -> Vec<Vec<MessageView>> {
    let mut pages = Vec::new();
    let mut header: Option<SessionHeader> = None;
    let mut cursor = None;
    loop {
        assert!(pages.len() <= MOST_PAGES, "the pages do not end");
        let read = view_within(index, &request(uuid, cursor, limit), budget).expect("a page");
        let size = usize::try_from(limit).expect("a small limit");
        assert!(
            read.page.items.len() <= size,
            "more messages than the limit"
        );
        assert!(
            !read.page.items.is_empty() || pages.is_empty(),
            "a page without messages after the first"
        );
        check_size(&read, budget);
        if let Some(first) = &header {
            assert_eq!(&read.header, first, "the header changed between pages");
        }
        header = Some(read.header);
        cursor = read.page.next_cursor;
        pages.push(read.page.items);
        if cursor.is_none() {
            return pages;
        }
    }
}

/// The row ids of the messages of every page.
fn page_ids(index: &TestIndex, uuid: &str, limit: u32, budget: usize) -> Vec<Vec<i64>> {
    pages(index, uuid, limit, budget)
        .into_iter()
        .map(|page| page.into_iter().map(|message| message.id).collect())
        .collect()
}

/// Bytes of the JSON of `value`.
fn json_size_of<T: Serialize + ?Sized>(value: &T) -> usize {
    serde_json::to_vec(value).expect("serializes").len()
}

/// Bytes that JSON takes for `text`, quotes left out.
fn json_size(text: &str) -> usize {
    json_size_of(text) - 2
}

/// Checks that the JSON of `read`, a page read with `budget`, takes no more than the
/// budget, its header and its frame; only a page of one message may take more, by the
/// envelopes of that message and of its blocks.
fn check_size(read: &SessionView, budget: usize) {
    let size = json_size_of(read);
    let most = PAGE_FRAME + json_size_of(&read.header) + budget;
    let first_blocks = read
        .page
        .items
        .first()
        .map_or(0, |first| first.blocks.len());
    let over = MESSAGE_ENVELOPE + first_blocks * BLOCK_ENVELOPE;
    assert!(
        size <= most + over,
        "{size} bytes of JSON, {most} + {over} at most"
    );
    if read.page.items.len() > 1 {
        assert!(size <= most, "{size} bytes of JSON, {most} at most");
    }
}

/// The text that a block shows, read through its serialized form.
fn shown(block: &BlockView) -> Option<String> {
    block.text.as_ref().map(|text| {
        let value = serde_json::to_value(text).expect("serializes");
        value.as_str().expect("a string").to_owned()
    })
}

/// Bytes of the stored text of a block of the kind `kind` that a page shows.
fn preview_of(kind: &str) -> usize {
    match kind {
        "text" | "title" => TEXT_PREVIEW,
        "tool_use" => INPUT_PREVIEW,
        "tool_result" => RESULT_PREVIEW,
        _ => 0,
    }
}

fn kind_of(name: &str) -> BlockKind {
    match name {
        "text" => BlockKind::Text,
        "tool_use" => BlockKind::ToolUse,
        "tool_result" => BlockKind::ToolResult,
        "thinking" => BlockKind::Thinking,
        "redacted_thinking" => BlockKind::RedactedThinking,
        "image" => BlockKind::Image,
        "document" => BlockKind::Document,
        "title" => BlockKind::Title,
        "other" => BlockKind::Other,
        _ => panic!("no kind {name}"),
    }
}

fn role_of(role: Option<&str>) -> Role {
    match role {
        Some("user") => Role::User,
        Some("assistant") => Role::Assistant,
        _ => panic!("no role {role:?}"),
    }
}

/// What a page shows of a stored text or tool name `part`: its first `most` bytes, cut
/// on a character boundary, and of those the characters that fit in `room` bytes of
/// JSON, which they are taken from; no room is left once a part is cut. Also whether
/// any of `part` is left out, and the bytes of JSON that what is shown takes.
fn expected_part(
    part: Option<&str>,
    most: usize,
    room: &mut usize,
) -> (Option<String>, bool, usize) {
    let Some(part) = part else {
        return (None, false, 0);
    };
    let start = &part[..part.floor_char_boundary(most)];
    let whole = json_size(start);
    if whole <= *room {
        *room -= whole;
        let shown = (!start.is_empty()).then(|| start.to_owned());
        return (shown, start.len() < part.len(), whole);
    }
    let mut kept = String::new();
    let mut used = 0;
    for character in start.chars() {
        let bytes = json_size(character.encode_utf8(&mut [0; 4]));
        if used + bytes > *room {
            break;
        }
        used += bytes;
        kept.push(character);
    }
    *room = 0;
    ((!kept.is_empty()).then_some(kept), true, used)
}

/// What a page shows of `block`, the block at `index`, with what is left of `room`
/// bytes, which it takes from, and the bytes that the block counts.
fn expected_block(index: u32, block: &NewBlock, room: &mut usize) -> (BlockView, usize) {
    *room = room.saturating_sub(BLOCK_ENVELOPE);
    let (tool_name, name_cut, name_bytes) =
        expected_part(block.tool_name.as_deref(), TOOL_NAME_MAX, room);
    let (text, text_cut, text_bytes) =
        expected_part(block.text.as_deref(), preview_of(block.kind), room);
    let view = BlockView {
        index,
        kind: kind_of(block.kind),
        text: text.map(ShownText::new),
        truncated: block.truncated || name_cut || text_cut,
        tool_name: tool_name.map(ShownText::new),
        is_error: block.is_error,
    };
    (view, BLOCK_ENVELOPE + name_bytes + text_bytes)
}

/// What a page shows of `message`, the message with the row id `id`, and the bytes that
/// it counts; the first message of a page shows what fits in `room` bytes.
fn expected_message(id: i64, message: &NewMessage, room: Option<usize>) -> (MessageView, usize) {
    let mut used = MESSAGE_ENVELOPE;
    let mut left = room.map_or(usize::MAX, |room| room.saturating_sub(MESSAGE_ENVELOPE));
    let mut blocks = Vec::new();
    for (index, block) in (0..).zip(&message.blocks) {
        let (view, bytes) = expected_block(index, block, &mut left);
        used += bytes;
        blocks.push(view);
    }
    let view = MessageView {
        id,
        role: role_of(message.role),
        ts: message.ts,
        is_sidechain: message.is_sidechain,
        is_meta: message.is_meta,
        is_compact_summary: message.is_compact_summary,
        blocks,
    };
    (view, used)
}

/// The messages of a session in the order of the view: those without a time by row
/// id, then those with one by time and row id.
fn in_view_order<'a>(messages: &[(i64, &'a NewMessage)]) -> Vec<(i64, &'a NewMessage)> {
    let mut ordered = messages.to_vec();
    ordered.sort_by_key(|(id, message)| (message.ts.is_some(), message.ts, *id));
    ordered
}

/// The pages of `messages`, given in the order of the view, read with `limit` and
/// `budget`.
fn expected_pages(
    messages: &[(i64, &NewMessage)],
    limit: usize,
    budget: usize,
) -> Vec<Vec<MessageView>> {
    let mut pages = Vec::new();
    let mut at = 0;
    loop {
        let mut page = Vec::new();
        let mut left = budget;
        while page.len() < limit && at < messages.len() {
            let (id, message) = messages[at];
            let first = page.is_empty();
            let (view, used) = expected_message(id, message, first.then_some(left));
            if !first && used > left {
                break;
            }
            left = left.saturating_sub(used);
            page.push(view);
            at += 1;
        }
        pages.push(page);
        if at == messages.len() {
            return pages;
        }
    }
}

#[test]
fn a_session_without_messages_gives_an_empty_last_page() {
    let mut index = TestIndex::new();
    let session = bare_session(&mut index);
    let read = view(&index, &request(&session.uuid, None, 1)).expect("a page");
    assert!(read.page.items.is_empty());
    assert_eq!(read.page.next_cursor, None);
    assert_eq!(read.header.id, session.uuid);
}

#[test]
fn unknown_session_is_not_found() {
    // Ids are matched as written: the same id in upper case is another session.
    let mut index = TestIndex::new();
    let session = bare_session(&mut index);
    let lettered = "abcdef00-0000-4000-8000-00000000000a";
    index
        .writer()
        .query_row(
            ADD_AGENT_SESSION_SQL,
            params![lettered, "", session.file],
            |_| Ok(()),
        )
        .expect("add a session");
    for id in [UNKNOWN_ID, &lettered.to_uppercase(), &session.uuid[..35]] {
        let expected = if id.len() == 36 {
            Err(QueryError::NotFound)
        } else {
            Err(QueryError::InvalidArgument(Argument::SessionId))
        };
        assert_eq!(view(&index, &request(id, None, 1)), expected, "{id}");
    }
    for id in [lettered, session.uuid.as_str()] {
        assert!(view(&index, &request(id, None, 1)).is_ok(), "{id}");
    }
}

#[test]
fn malformed_session_id_is_an_invalid_argument() {
    let mut index = TestIndex::new();
    let session = bare_session(&mut index);
    let refused = Err(QueryError::InvalidArgument(Argument::SessionId));
    let valid = "0123abcd-ABCD-4ef0-8a9b-0123456789ab";
    assert_eq!(
        view(&index, &request(valid, None, 1)),
        Err(QueryError::NotFound)
    );
    let malformed = [
        String::new(),
        valid[1..].to_owned(),
        format!("{valid}0"),
        valid.replace('a', "g"),
        valid.replacen('-', "0", 1),
        "0123abc-dABCD-4ef0-8a9b-0123456789ab".to_owned(),
        valid.replace('-', "_"),
        format!(" {}", &valid[1..]),
        format!("{}\u{e9}", &valid[..34]),
        format!("/home/{CANARY}/projects/{}", &session.uuid[..8]),
        format!("{}.jsonl", &session.uuid[..30]),
    ];
    for id in malformed {
        assert_eq!(view(&index, &request(&id, None, 1)), refused, "{id:?}");
    }
}

#[test]
fn agent_ids_are_checked_and_looked_up() {
    let mut index = TestIndex::new();
    let main = bare_session(&mut index);
    let main_message = add_message(&mut index, &main, &message(Some(1), vec![text("main")]));
    let agent = add_agent_session(&mut index, &main, AGENT);
    let agent_message = add_message(&mut index, &agent, &message(Some(2), vec![text("side")]));
    let read = |agent_id: Option<&str>| {
        view(
            &index,
            &SessionRequest {
                agent_id: agent_id.map(str::to_owned),
                ..request(&main.uuid, None, 5)
            },
        )
        .map(|read| {
            read.page
                .items
                .iter()
                .map(|message| message.id)
                .collect::<Vec<_>>()
        })
    };
    assert_eq!(read(None), Ok(vec![main_message]));
    assert_eq!(read(Some("")), Ok(vec![main_message]));
    assert_eq!(read(Some(AGENT)), Ok(vec![agent_message]));
    let longest = "a_-Z9".repeat(13);
    let longest = &longest[..64];
    for absent in ["agent-2", "A", "_", "-", longest] {
        assert_eq!(read(Some(absent)), Err(QueryError::NotFound), "{absent}");
    }
    let refused = Err(QueryError::InvalidArgument(Argument::AgentId));
    let too_long = format!("{longest}a");
    for malformed in [
        too_long.as_str(),
        "agent 1",
        "agent.1",
        "agent/1",
        " ",
        "agent\u{e9}",
        "agent\n",
        CANARY.replace('-', ":").as_str(),
    ] {
        assert_eq!(read(Some(malformed)), refused, "{malformed:?}");
    }
}

#[test]
fn limit_outside_one_to_two_hundred_is_refused() {
    let mut index = TestIndex::new();
    let session = bare_session(&mut index);
    add_message(&mut index, &session, &message(None, vec![text("a")]));
    let refused = Err(QueryError::InvalidArgument(Argument::Limit));
    for limit in [0, MESSAGE_PAGE_MAX + 1, u32::MAX] {
        assert_eq!(view(&index, &request(&session.uuid, None, limit)), refused);
    }
    for limit in [1, MESSAGE_PAGE_MAX] {
        let read = view(&index, &request(&session.uuid, None, limit)).expect("a page");
        assert_eq!(read.page.items.len(), 1);
    }
}

#[test]
fn arguments_are_checked_in_order() {
    let mut index = TestIndex::new();
    let session = bare_session(&mut index);
    let garbage = Some(Cursor::new(CANARY.to_owned()));
    let all_bad = SessionRequest {
        id: "x".to_owned(),
        agent_id: Some("a b".to_owned()),
        cursor: garbage.clone(),
        limit: 0,
    };
    let limit = Err(QueryError::InvalidArgument(Argument::Limit));
    assert_eq!(view(&index, &all_bad), limit);
    let id_bad = SessionRequest {
        limit: 1,
        ..all_bad
    };
    let id = Err(QueryError::InvalidArgument(Argument::SessionId));
    assert_eq!(view(&index, &id_bad), id);
    let agent_bad = SessionRequest {
        id: UNKNOWN_ID.to_owned(),
        ..id_bad
    };
    let agent = Err(QueryError::InvalidArgument(Argument::AgentId));
    assert_eq!(view(&index, &agent_bad), agent);
    let unknown = SessionRequest {
        agent_id: None,
        ..agent_bad
    };
    assert_eq!(view(&index, &unknown), Err(QueryError::NotFound));
    let cursor_bad = SessionRequest {
        id: session.uuid,
        ..unknown
    };
    assert_eq!(view(&index, &cursor_bad), Err(QueryError::InvalidCursor));
}

#[test]
fn the_view_serializes_exactly_with_text_in_text_fields_only() {
    let mut index = TestIndex::new();
    let project = index.add_project(&format!("/work/{CANARY}"), CANARY);
    let session = add_session(
        &mut index,
        NewSession {
            project_id: Some(project),
            cwd: Some(format!("/work/{CANARY}")),
            title: Some(format!("title {CANARY}")),
            first_ts: Some(-2),
            last_ts: Some(9),
            source_gone: true,
            ..NewSession::default()
        },
    );
    let ids = add_messages(
        &mut index,
        &session,
        &[
            NewMessage {
                kind: "assistant",
                role: Some("assistant"),
                ts: Some(-2),
                is_sidechain: true,
                blocks: vec![
                    text(&format!("text {CANARY}")),
                    NewBlock {
                        tool_name: Some(format!("tool {CANARY}")),
                        ..block("tool_use", &format!("command: {CANARY}"))
                    },
                    NewBlock::default(),
                ],
                ..NewMessage::default()
            },
            NewMessage {
                ts: Some(9),
                is_meta: true,
                is_compact_summary: true,
                blocks: vec![NewBlock {
                    is_error: Some(true),
                    truncated: true,
                    ..block("tool_result", &format!("result {CANARY}"))
                }],
                ..NewMessage::default()
            },
        ],
    );
    let read = view(&index, &request(&session.uuid, None, 5)).expect("a page");
    assert_eq!(
        serde_json::to_value(&read).expect("serializes"),
        json!({
            "header": {
                "id": session.uuid,
                "project_id": project,
                "title": format!("title {CANARY}"),
                "cwd": format!("/work/{CANARY}"),
                "first_ts": -2,
                "last_ts": 9,
                "source_gone": true,
            },
            "page": {
                "items": [
                    {
                        "id": ids[0],
                        "role": "assistant",
                        "ts": -2,
                        "is_sidechain": true,
                        "is_meta": false,
                        "is_compact_summary": false,
                        "blocks": [
                            {"index": 0, "kind": "text", "text": format!("text {CANARY}"),
                             "truncated": false, "tool_name": null, "is_error": null},
                            {"index": 1, "kind": "tool_use", "text": format!("command: {CANARY}"),
                             "truncated": false, "tool_name": format!("tool {CANARY}"),
                             "is_error": null},
                            {"index": 2, "kind": "text", "text": null, "truncated": false,
                             "tool_name": null, "is_error": null},
                        ],
                    },
                    {
                        "id": ids[1],
                        "role": "user",
                        "ts": 9,
                        "is_sidechain": false,
                        "is_meta": true,
                        "is_compact_summary": true,
                        "blocks": [
                            {"index": 0, "kind": "tool_result",
                             "text": format!("result {CANARY}"), "truncated": true,
                             "tool_name": null, "is_error": true},
                        ],
                    },
                ],
                "next_cursor": null,
            },
        })
    );
    for output in [format!("{read:?}"), format!("{read:#?}")] {
        assert!(!output.contains(CANARY), "the debug output shows the text");
    }
}

#[test]
fn a_header_without_title_project_cwd_or_time_has_nulls() {
    let mut index = TestIndex::new();
    let session = bare_session(&mut index);
    let read = view(&index, &request(&session.uuid, None, 5)).expect("a page");
    assert_eq!(
        serde_json::to_value(&read.header).expect("serializes"),
        json!({
            "id": session.uuid,
            "project_id": null,
            "title": null,
            "cwd": null,
            "first_ts": null,
            "last_ts": null,
            "source_gone": false,
        })
    );
}

#[test]
fn a_gone_session_is_read_with_its_flag() {
    let mut index = TestIndex::new();
    let session = add_session(
        &mut index,
        NewSession {
            source_gone: true,
            ..NewSession::default()
        },
    );
    let ids = add_messages(
        &mut index,
        &session,
        &[
            message(Some(1), vec![text("a")]),
            message(Some(2), vec![text("b")]),
        ],
    );
    let first = view(&index, &request(&session.uuid, None, 1)).expect("a page");
    assert!(first.header.source_gone);
    let second = view(
        &index,
        &request(&session.uuid, first.page.next_cursor.clone(), 1),
    )
    .expect("a page");
    assert!(second.header.source_gone);
    let read: Vec<i64> = [first, second]
        .iter()
        .flat_map(|read| read.page.items.iter().map(|message| message.id))
        .collect();
    assert_eq!(read, ids);
}

#[test]
fn messages_come_untimed_first_then_by_time_and_row_id() {
    let mut index = TestIndex::new();
    let session = bare_session(&mut index);
    let times = [
        Some(5),
        None,
        Some(i64::MAX),
        Some(-1),
        Some(5),
        None,
        Some(i64::MIN),
        Some(0),
        Some(5),
    ];
    let messages: Vec<NewMessage> = times.iter().map(|&ts| message(ts, Vec::new())).collect();
    let ids = add_messages(&mut index, &session, &messages);
    let order = [1, 5, 6, 3, 7, 0, 4, 8, 2].map(|n| ids[n]);
    for limit in [1, 2, 3, 4, 9, MESSAGE_PAGE_MAX] {
        let read = page_ids(&index, &session.uuid, limit, PAGE_BUDGET).concat();
        assert_eq!(read, order, "limit {limit}");
    }
}

#[test]
fn messages_at_the_ends_of_the_row_ids_are_shown() {
    let cases: [[(Option<i64>, i64); 5]; 2] = [
        [
            (None, i64::MAX),
            (None, i64::MIN),
            (Some(i64::MIN), i64::MIN + 1),
            (Some(i64::MAX), i64::MAX - 1),
            (Some(i64::MAX), -1),
        ],
        [
            (Some(i64::MAX), i64::MAX),
            (Some(i64::MIN), i64::MIN),
            (None, 0),
            (None, i64::MAX - 1),
            (Some(i64::MIN), i64::MIN + 1),
        ],
    ];
    for messages in cases {
        let mut index = TestIndex::new();
        let session = bare_session(&mut index);
        let added: Vec<(i64, NewMessage)> = messages
            .iter()
            .map(|&(ts, id)| {
                let new = NewMessage {
                    id: Some(id),
                    ..message(ts, vec![text("x")])
                };
                (add_message(&mut index, &session, &new), new)
            })
            .collect();
        let refs: Vec<(i64, &NewMessage)> = added.iter().map(|(id, new)| (*id, new)).collect();
        let want: Vec<i64> = in_view_order(&refs).iter().map(|(id, _)| *id).collect();
        for limit in [1, 2, 3, MESSAGE_PAGE_MAX] {
            let read = page_ids(&index, &session.uuid, limit, PAGE_BUDGET).concat();
            assert_eq!(read, want, "{messages:?}, limit {limit}");
        }
    }
}

#[test]
fn title_records_and_other_sessions_are_left_out() {
    let mut index = TestIndex::new();
    let session = bare_session(&mut index);
    let other = bare_session(&mut index);
    let mut kept = Vec::new();
    for (n, kind) in ["ai-title", "custom-title", "agent-name"]
        .into_iter()
        .enumerate()
    {
        let ts = i64::try_from(n).expect("small");
        add_message(
            &mut index,
            &session,
            &NewMessage {
                kind,
                role: None,
                blocks: vec![block("title", "a title")],
                ..NewMessage::default()
            },
        );
        kept.push(add_message(
            &mut index,
            &session,
            &message(Some(ts), Vec::new()),
        ));
        add_message(&mut index, &other, &message(Some(ts), Vec::new()));
        add_message(&mut index, &other, &message(None, Vec::new()));
    }
    let read = page_ids(&index, &session.uuid, 2, PAGE_BUDGET).concat();
    assert_eq!(read, kept);
}

#[test]
fn two_hundred_and_one_messages_take_two_pages() {
    let mut index = TestIndex::new();
    let session = bare_session(&mut index);
    let messages = vec![message(None, Vec::new()); 201];
    let ids = add_messages(&mut index, &session, &messages);
    let read = page_ids(&index, &session.uuid, MESSAGE_PAGE_MAX, PAGE_BUDGET);
    assert_eq!(read, [ids[..200].to_vec(), ids[200..].to_vec()]);
}

#[test]
fn exactly_two_hundred_messages_end_without_a_cursor() {
    let mut index = TestIndex::new();
    let session = bare_session(&mut index);
    let messages = vec![message(Some(3), Vec::new()); 200];
    let ids = add_messages(&mut index, &session, &messages);
    let read = view(&index, &request(&session.uuid, None, MESSAGE_PAGE_MAX)).expect("a page");
    assert_eq!(read.page.next_cursor, None);
    let read_ids: Vec<i64> = read.page.items.iter().map(|message| message.id).collect();
    assert_eq!(read_ids, ids);
}

#[test]
fn a_smaller_limit_takes_more_pages() {
    let mut index = TestIndex::new();
    let session = bare_session(&mut index);
    let times = [None, Some(1), None, Some(2), Some(2), Some(3), None];
    let messages: Vec<NewMessage> = times.iter().map(|&ts| message(ts, Vec::new())).collect();
    let ids = add_messages(&mut index, &session, &messages);
    let order = [0, 2, 6, 1, 3, 4, 5].map(|n| ids[n]);
    let chunks = |size: usize| order.chunks(size).map(<[i64]>::to_vec).collect::<Vec<_>>();
    for limit in [1_u32, 2, 3, 6, 7] {
        let size = usize::try_from(limit).expect("small");
        let read = page_ids(&index, &session.uuid, limit, PAGE_BUDGET);
        assert_eq!(read, chunks(size), "limit {limit}");
    }
    let first = view(&index, &request(&session.uuid, None, 3)).expect("a page");
    let untimed = first.page.next_cursor.expect("a cursor");
    assert_eq!(
        untimed.as_str(),
        format!("M1.{}.N.{}", session.row, order[2])
    );
    let second = view(&index, &request(&session.uuid, Some(untimed), 2)).expect("a page");
    let timed = second.page.next_cursor.expect("a cursor");
    assert_eq!(
        timed.as_str(),
        format!("M1.{}.T.2.{}", session.row, order[4])
    );
}

/// `len` bytes of text.
fn filler(len: usize) -> String {
    "a".repeat(len)
}

/// Bytes that a message of one block of 8 KiB of text counts.
const FULL_MESSAGE: usize = 149 + 106 + 8192;

/// Adds the messages given to `session` in one transaction and returns their row ids.
fn add_many(index: &mut TestIndex, session: &TestSession, messages: &[NewMessage]) -> Vec<i64> {
    index.writer().execute_batch(BEGIN_SQL).expect("begin");
    let ids = add_messages(index, session, messages);
    index.writer().execute_batch(COMMIT_SQL).expect("commit");
    ids
}

/// The number of messages on each page of the session `uuid`, read with `budget`.
fn page_lengths(index: &TestIndex, uuid: &str, budget: usize) -> Vec<usize> {
    pages(index, uuid, MESSAGE_PAGE_MAX, budget)
        .iter()
        .map(Vec::len)
        .collect()
}

#[test]
fn a_page_holds_exactly_its_budget() {
    // 62 messages of 8 KiB of text count 523 714 bytes; a message of 319 bytes of text
    // counts the 574 bytes left, so 63 messages fill the first page, and the message
    // after them, of one byte, starts the second.
    assert_eq!(
        FULL_MESSAGE,
        MESSAGE_ENVELOPE + BLOCK_ENVELOPE + TEXT_PREVIEW
    );
    assert_eq!(PAGE_BUDGET - 62 * FULL_MESSAGE, 574);
    let mut index = TestIndex::new();
    let session = bare_session(&mut index);
    let mut messages = vec![message(None, vec![text(&filler(TEXT_PREVIEW))]); 62];
    messages.push(message(None, vec![text(&filler(319))]));
    messages.push(message(None, vec![text("z")]));
    let ids = add_many(&mut index, &session, &messages);
    let read = pages(&index, &session.uuid, MESSAGE_PAGE_MAX, PAGE_BUDGET);
    let read_ids: Vec<Vec<i64>> = read
        .iter()
        .map(|page| page.iter().map(|message| message.id).collect())
        .collect();
    assert_eq!(read_ids, [ids[..63].to_vec(), ids[63..].to_vec()]);
    assert!(
        read.concat()
            .iter()
            .all(|message| !message.blocks[0].truncated)
    );
}

#[test]
fn a_page_stops_before_its_budget() {
    // One byte more than the budget: the message that holds it starts the second page.
    let mut index = TestIndex::new();
    let session = bare_session(&mut index);
    let mut messages = vec![message(None, vec![text(&filler(TEXT_PREVIEW))]); 62];
    messages.push(message(None, vec![text(&filler(320))]));
    messages.push(message(None, vec![text("y")]));
    let ids = add_many(&mut index, &session, &messages);
    let read = page_ids(&index, &session.uuid, MESSAGE_PAGE_MAX, PAGE_BUDGET);
    assert_eq!(read, [ids[..62].to_vec(), ids[62..].to_vec()]);
}

#[test]
fn the_budget_counts_bytes_not_characters() {
    // Characters of two bytes: 4 096 of them fill the 8 KiB preview of a block, and
    // the pages are those of the same bytes of ASCII.
    let mut index = TestIndex::new();
    let session = bare_session(&mut index);
    let wide = "\u{e9}".repeat(TEXT_PREVIEW / 2);
    let mut messages = vec![message(None, vec![text(&wide)]); 62];
    let last = format!("a{}", "\u{e9}".repeat(159));
    messages.push(message(None, vec![text(&last)]));
    messages.push(message(None, vec![text("z")]));
    let ids = add_many(&mut index, &session, &messages);
    let read = page_ids(&index, &session.uuid, MESSAGE_PAGE_MAX, PAGE_BUDGET);
    assert_eq!(read, [ids[..63].to_vec(), ids[63..].to_vec()]);
}

#[test]
fn escapes_count_as_json_writes_them() {
    // 64 messages of 8 KiB of one character each: a control character takes six bytes
    // of JSON, a quote two, the delete character one; so 10, 31 or 62 messages fit on
    // a page.
    let cases = [
        ("\u{1}", vec![10, 10, 10, 10, 10, 10, 4]),
        ("\"", vec![31, 31, 2]),
        ("\\", vec![31, 31, 2]),
        ("\n", vec![31, 31, 2]),
        ("\u{7f}", vec![62, 2]),
    ];
    for (character, lengths) in cases {
        let mut index = TestIndex::new();
        let session = bare_session(&mut index);
        let block = text(&character.repeat(TEXT_PREVIEW));
        let messages = vec![message(None, vec![block]); 64];
        add_many(&mut index, &session, &messages);
        let read = page_lengths(&index, &session.uuid, PAGE_BUDGET);
        assert_eq!(read, lengths, "{character:?}");
    }
}

#[test]
fn blocks_without_text_count_their_envelopes() {
    // 200 messages of 64 calls of a tool without input: each message counts 149 bytes,
    // and each block 106 and the 4 bytes of its tool name, 7 189 bytes in all; 72 such
    // messages fit on a page.
    let mut index = TestIndex::new();
    let session = bare_session(&mut index);
    let call = NewBlock {
        kind: "tool_use",
        tool_name: Some("Bash".to_owned()),
        ..NewBlock::default()
    };
    let messages = vec![message(None, vec![call; 64]); 200];
    add_many(&mut index, &session, &messages);
    assert_eq!(
        page_lengths(&index, &session.uuid, PAGE_BUDGET),
        [72, 72, 56]
    );
}

#[test]
fn tool_names_are_cut_and_counted() {
    let mut index = TestIndex::new();
    let session = bare_session(&mut index);
    let names = [
        (filler(TOOL_NAME_MAX), Some(filler(TOOL_NAME_MAX)), false),
        (filler(TOOL_NAME_MAX + 1), Some(filler(TOOL_NAME_MAX)), true),
        (format!("{}\u{e9}", filler(255)), Some(filler(255)), true),
        (format!("{}\u{1f600}", filler(253)), Some(filler(253)), true),
        (filler(1 << 20), Some(filler(TOOL_NAME_MAX)), true),
        (String::new(), None, false),
    ];
    let blocks: Vec<NewBlock> = names
        .iter()
        .map(|(name, ..)| NewBlock {
            kind: "tool_use",
            tool_name: Some(name.clone()),
            ..NewBlock::default()
        })
        .collect();
    add_message(&mut index, &session, &message(None, blocks));
    let read = view(&index, &request(&session.uuid, None, 1)).expect("a page");
    for (block, (name, shown_name, cut)) in read.page.items[0].blocks.iter().zip(&names) {
        let got = serde_json::to_value(&block.tool_name).expect("serializes");
        assert_eq!(got, json!(shown_name), "{}", name.len());
        assert_eq!(block.truncated, *cut, "{}", name.len());
    }
    // Messages of a tool call with a name of 300 bytes count the 256 bytes shown of
    // it: 511 bytes each, so a budget of 1 533 bytes takes three of them, and one of
    // 1 532 bytes takes two.
    let mut index = TestIndex::new();
    let session = bare_session(&mut index);
    let call = NewBlock {
        kind: "tool_use",
        tool_name: Some(filler(300)),
        ..NewBlock::default()
    };
    add_many(&mut index, &session, &vec![message(None, vec![call]); 6]);
    assert_eq!(page_lengths(&index, &session.uuid, 1533), [3, 3]);
    assert_eq!(page_lengths(&index, &session.uuid, 1532), [2, 2, 2]);
}

#[test]
fn the_header_shows_the_start_of_a_long_title_and_working_directory() {
    let mut index = TestIndex::new();
    let control = "\u{1}".repeat(HEADER_TEXT_MAX + 7);
    let session = add_session(
        &mut index,
        NewSession {
            title: Some(control.clone()),
            cwd: Some(format!("{}\u{20ac}", filler(HEADER_TEXT_MAX - 1))),
            ..NewSession::default()
        },
    );
    let read = view(&index, &request(&session.uuid, None, 1)).expect("a page");
    let header = serde_json::to_value(&read.header).expect("serializes");
    assert_eq!(header["title"], json!(control[..HEADER_TEXT_MAX]));
    assert_eq!(header["cwd"], json!(filler(HEADER_TEXT_MAX - 1)));
    assert!(json_size_of(&read.header) <= HEADER_JSON_MAX);
    let exact = add_session(
        &mut index,
        NewSession {
            title: Some(filler(HEADER_TEXT_MAX)),
            cwd: Some(String::new()),
            ..NewSession::default()
        },
    );
    let read = view(&index, &request(&exact.uuid, None, 1)).expect("a page");
    let header = serde_json::to_value(&read.header).expect("serializes");
    assert_eq!(header["title"], json!(filler(HEADER_TEXT_MAX)));
    assert_eq!(header["cwd"], json!(""));
}

#[test]
fn the_envelopes_hold_any_message_and_block_without_text() {
    let kinds = [
        BlockKind::Text,
        BlockKind::ToolUse,
        BlockKind::ToolResult,
        BlockKind::Thinking,
        BlockKind::RedactedThinking,
        BlockKind::Image,
        BlockKind::Document,
        BlockKind::Title,
        BlockKind::Other,
    ];
    let last = u32::try_from(MAX_CONTENT_BLOCKS - 1).expect("small");
    let mut blocks = Vec::new();
    for (kind, index) in kinds.iter().flat_map(|kind| [(*kind, 0), (*kind, last)]) {
        for (truncated, is_error) in [false, true].into_iter().flat_map(|truncated| {
            [None, Some(false), Some(true)].map(|is_error| (truncated, is_error))
        }) {
            for empty in [None, Some(String::new())] {
                blocks.push(BlockView {
                    index,
                    kind,
                    text: empty.clone().map(ShownText::new),
                    truncated,
                    tool_name: empty.map(ShownText::new),
                    is_error,
                });
            }
        }
    }
    let block_sizes = blocks.iter().map(|block| json_size_of(block) + 1);
    assert_eq!(block_sizes.max(), Some(BLOCK_ENVELOPE));
    let mut message_sizes = Vec::new();
    for (role, id) in [Role::User, Role::Assistant]
        .into_iter()
        .flat_map(|role| [i64::MIN, -1, 0, i64::MAX].map(|id| (role, id)))
    {
        for (ts, flags) in [None, Some(i64::MIN), Some(i64::MAX)]
            .into_iter()
            .flat_map(|ts| (0..8_u8).map(move |flags| (ts, flags)))
        {
            let message = MessageView {
                id,
                role,
                ts,
                is_sidechain: flags & 1 != 0,
                is_meta: flags & 2 != 0,
                is_compact_summary: flags & 4 != 0,
                blocks: Vec::new(),
            };
            message_sizes.push(json_size_of(&message) + 1);
        }
    }
    assert_eq!(message_sizes.into_iter().max(), Some(MESSAGE_ENVELOPE));
    // With text and a tool name, a block takes at most its envelope and their JSON, and
    // a message its envelope and its blocks.
    let texts = ["", "a", "\u{1}\"\\\n", "\u{1f600}"];
    let mut message = MessageView {
        id: i64::MIN,
        role: Role::Assistant,
        ts: Some(i64::MIN),
        is_sidechain: false,
        is_meta: false,
        is_compact_summary: false,
        blocks: Vec::new(),
    };
    let mut counted = MESSAGE_ENVELOPE;
    for (text, name) in texts
        .iter()
        .flat_map(|text| texts.map(|name| (*text, name)))
    {
        let block = BlockView {
            text: Some(ShownText::new(text.to_owned())),
            tool_name: Some(ShownText::new(name.to_owned())),
            ..blocks[blocks.len() - 1].clone()
        };
        let bytes = BLOCK_ENVELOPE + json_size(text) + json_size(name);
        assert!(json_size_of(&block) < bytes, "{text:?} {name:?}");
        counted += bytes;
        message.blocks.push(block);
    }
    assert!(json_size_of(&message) < counted);
}

#[test]
fn the_page_bounds_add_up() {
    let largest = "\u{1}".repeat(HEADER_TEXT_MAX);
    let header = SessionHeader {
        id: UNKNOWN_ID.to_owned(),
        project_id: Some(i64::MIN),
        title: Some(ShownText::new(largest.clone())),
        cwd: Some(ShownText::new(largest)),
        first_ts: Some(i64::MIN),
        last_ts: Some(i64::MIN),
        source_gone: false,
    };
    assert_eq!(json_size_of(&header), HEADER_JSON_MAX);
    let frame = SessionView {
        header,
        page: Page {
            items: Vec::new(),
            next_cursor: Some(Cursor::new("1".repeat(CURSOR_MAX_LEN))),
        },
    };
    assert_eq!(json_size_of(&frame), HEADER_JSON_MAX + PAGE_FRAME);
    assert_eq!(PAGE_BUDGET + HEADER_JSON_MAX + PAGE_FRAME, PAGE_JSON_MAX);
    let over = MESSAGE_ENVELOPE + MAX_CONTENT_BLOCKS * BLOCK_ENVELOPE;
    assert_eq!(PAGE_JSON_MAX + over, ONE_MESSAGE_PAGE_JSON_MAX);
    const { assert!(ONE_MESSAGE_PAGE_JSON_MAX < 1 << 20) };
}

#[test]
fn a_page_of_the_largest_message_stays_within_its_bound() {
    // The largest header, then a message of the most blocks, the first 30 of them with
    // the longest tool name and 4 KiB of input, all of control characters, and the
    // others with the tool name only: the page holds that message alone, past the
    // budget, and the next page holds the message after it.
    let mut index = TestIndex::new();
    let control = "\u{1}".repeat(HEADER_TEXT_MAX);
    let session = add_session(
        &mut index,
        NewSession {
            title: Some(control.clone()),
            cwd: Some(control),
            first_ts: Some(i64::MIN),
            last_ts: Some(i64::MIN),
            ..NewSession::default()
        },
    );
    let name = "\u{1}".repeat(TOOL_NAME_MAX);
    let call = NewBlock {
        kind: "tool_use",
        tool_name: Some(name.clone()),
        ..block("tool_use", &"\u{1}".repeat(INPUT_PREVIEW))
    };
    let named = NewBlock {
        text: None,
        ..call.clone()
    };
    let mut blocks = vec![call; 30];
    blocks.resize(MAX_CONTENT_BLOCKS, named);
    let largest = NewMessage {
        kind: "assistant",
        role: Some("assistant"),
        ts: Some(i64::MIN),
        blocks,
        ..NewMessage::default()
    };
    let ids = add_many(
        &mut index,
        &session,
        &[largest, message(None, vec![text("a")])],
    );
    let first = view(&index, &request(&session.uuid, None, MESSAGE_PAGE_MAX)).expect("a page");
    let first_ids: Vec<i64> = first.page.items.iter().map(|message| message.id).collect();
    assert_eq!(first_ids, [ids[1]]);
    let next = first.page.next_cursor;
    let read = view(&index, &request(&session.uuid, next, MESSAGE_PAGE_MAX)).expect("a page");
    let read_ids: Vec<i64> = read.page.items.iter().map(|message| message.id).collect();
    assert_eq!(read_ids, [ids[0]]);
    let size = json_size_of(&read);
    assert!(size > PAGE_JSON_MAX, "{size}");
    assert!(size <= ONE_MESSAGE_PAGE_JSON_MAX, "{size}");
    // Each of the first 19 blocks counts 26 218 bytes, so the room runs out inside the
    // input of the block at index 19.
    let truncated: Vec<bool> = read.page.items[0]
        .blocks
        .iter()
        .map(|block| block.truncated)
        .collect();
    let mut expected = vec![false; 19];
    expected.resize(MAX_CONTENT_BLOCKS, true);
    assert_eq!(truncated, expected);
    assert_eq!(read.page.next_cursor, None);
}

#[test]
fn a_single_message_over_the_budget_comes_alone_with_later_blocks_withheld() {
    // 1 000 bytes, then 70 blocks of 8 KiB: the budget runs out inside the block at
    // index 64, after 152 of its bytes, where a character of three bytes starts; the
    // blocks after it show no text.
    let mut index = TestIndex::new();
    let session = bare_session(&mut index);
    let straddling = format!("{}\u{20ac}{}", filler(152), filler(1000));
    let mut blocks = vec![text(&filler(1000))];
    blocks.extend(vec![text(&filler(TEXT_PREVIEW)); 63]);
    blocks.push(text(&straddling));
    blocks.extend(vec![text(&filler(TEXT_PREVIEW)); 6]);
    blocks.push(NewBlock {
        kind: "thinking",
        ..NewBlock::default()
    });
    blocks.push(block("tool_result", "ok"));
    let ids = add_messages(
        &mut index,
        &session,
        &[message(None, blocks), message(None, vec![text("next")])],
    );
    let first = view(&index, &request(&session.uuid, None, MESSAGE_PAGE_MAX)).expect("a page");
    assert_eq!(first.page.items.len(), 1, "the first message comes alone");
    let shown_blocks = &first.page.items[0].blocks;
    assert_eq!(shown_blocks.len(), 73);
    let lens: Vec<Option<usize>> = shown_blocks
        .iter()
        .map(|block| shown(block).map(|text| text.len()))
        .collect();
    let mut expected = vec![Some(1000)];
    expected.extend([Some(TEXT_PREVIEW); 63]);
    expected.push(Some(152));
    expected.extend([None; 8]);
    assert_eq!(lens, expected);
    let truncated: Vec<bool> = shown_blocks.iter().map(|block| block.truncated).collect();
    let mut expected = vec![false; 64];
    expected.extend([true; 7]);
    expected.extend([false, true]);
    assert_eq!(truncated, expected);
    assert_eq!(shown(&shown_blocks[64]).expect("text"), filler(152));
    let cursor = first.page.next_cursor.expect("a cursor");
    let second = view(
        &index,
        &request(&session.uuid, Some(cursor), MESSAGE_PAGE_MAX),
    )
    .expect("a page");
    let second_ids: Vec<i64> = second.page.items.iter().map(|message| message.id).collect();
    assert_eq!(second_ids, [ids[1]]);
    assert_eq!(second.page.next_cursor, None);
}

#[test]
fn a_block_that_fills_the_room_left_shows_whole() {
    // The first message of a page: block A, then block B. The page has room for the
    // envelopes of the message and of A, then `room` bytes. A shows its preview when
    // it fits, and B its text when its envelope and its text fit in what A leaves.
    let cut_a = format!("{}\u{20ac}b", filler(TEXT_PREVIEW - 1));
    let whole_a = filler(TEXT_PREVIEW);
    // A, room, B; then the bytes A shows and whether it is cut, and what B shows and
    // whether it is cut.
    let cases = [
        (&cut_a, 8192, "z", 8191, true, None, true),
        (&cut_a, 8191 + 106 - 1, "", 8191, true, None, false),
        (&cut_a, 8191 + 106, "", 8191, true, None, false),
        (&cut_a, 8191 + 106, "z", 8191, true, None, true),
        (&cut_a, 8191 + 106 + 1, "z", 8191, true, Some("z"), false),
        (&cut_a, 8191 + 106 + 2, "z", 8191, true, Some("z"), false),
        (&cut_a, 8191 + 106 + 1, "zz", 8191, true, Some("z"), true),
        (&cut_a, 8191 + 106 + 2, "zz", 8191, true, Some("zz"), false),
        (&cut_a, 8191 + 106 + 3, "zz", 8191, true, Some("zz"), false),
        (&cut_a, 8191, "z", 8191, true, None, true),
        (&cut_a, 8190, "z", 8190, true, None, true),
        (&whole_a, 8192, "z", 8192, false, None, true),
        (&whole_a, 8192 + 106, "z", 8192, false, None, true),
        (&whole_a, 8192 + 106 + 1, "z", 8192, false, Some("z"), false),
        (&whole_a, 8191, "z", 8191, true, None, true),
    ];
    for (a, room, b, a_len, a_cut, b_shown, b_cut) in cases {
        let mut index = TestIndex::new();
        let session = bare_session(&mut index);
        add_message(&mut index, &session, &message(None, vec![text(a), text(b)]));
        let budget = MESSAGE_ENVELOPE + BLOCK_ENVELOPE + room;
        let read = view_within(&index, &request(&session.uuid, None, 1), budget).expect("a page");
        let blocks = &read.page.items[0].blocks;
        let case = format!("A of {} bytes, room {room}, B {b:?}", a.len());
        assert_eq!(
            shown(&blocks[0]).map(|text| text.len()),
            Some(a_len),
            "{case}"
        );
        assert_eq!(blocks[0].truncated, a_cut, "{case}");
        assert_eq!(shown(&blocks[1]).as_deref(), b_shown, "{case}");
        assert_eq!(blocks[1].truncated, b_cut, "{case}");
    }
}

#[test]
fn every_page_moves_on() {
    // Each message counts more than the budget: each page holds one, cut. The message
    // and its first block count 255 bytes before its text.
    let mut index = TestIndex::new();
    let session = bare_session(&mut index);
    let messages: Vec<NewMessage> = (0..5)
        .map(|n| message(Some(n), vec![text(&filler(150)), text(&filler(30))]))
        .collect();
    let ids = add_messages(&mut index, &session, &messages);
    let cases = [
        (0, 0),
        (1, 0),
        (254, 0),
        (255, 0),
        (256, 1),
        (354, 99),
        (355, 100),
        (404, 149),
    ];
    for (budget, first_text) in cases {
        let read = pages(&index, &session.uuid, MESSAGE_PAGE_MAX, budget);
        let read_ids: Vec<Vec<i64>> = read
            .iter()
            .map(|page| page.iter().map(|message| message.id).collect())
            .collect();
        let alone: Vec<Vec<i64>> = ids.iter().map(|id| vec![*id]).collect();
        assert_eq!(read_ids, alone, "budget {budget}");
        for page in &read {
            let blocks = &page[0].blocks;
            assert_eq!(
                shown(&blocks[0]).map_or(0, |text| text.len()),
                first_text,
                "budget {budget}"
            );
            assert_eq!(shown(&blocks[1]), None);
            assert!(blocks.iter().all(|block| block.truncated));
        }
    }
}

#[test]
fn a_message_that_does_not_fit_is_read_no_further() {
    // The first message counts 260 bytes, so 260 of the budget of 520 are left; the
    // second counts 261 with its first block, so the page ends before it without
    // reading its second block, whose stored bytes are not text. Read as the first of
    // the next page, the block is refused.
    let mut index = TestIndex::new();
    let session = bare_session(&mut index);
    let ids = add_messages(
        &mut index,
        &session,
        &[
            message(None, vec![text("12345")]),
            message(None, vec![text("123456"), text("x")]),
        ],
    );
    index
        .writer()
        .execute(RAW_TEXT_SQL, params![ids[1], 1, b"\xff\xfe".as_slice()])
        .expect("store bytes that are not text");
    let first = view_within(&index, &request(&session.uuid, None, 5), 520).expect("a page");
    let first_ids: Vec<i64> = first.page.items.iter().map(|message| message.id).collect();
    assert_eq!(first_ids, [ids[0]]);
    let next = first.page.next_cursor;
    assert_eq!(
        view_within(&index, &request(&session.uuid, next, 5), 520),
        Err(QueryError::Unexpected)
    );
}

#[test]
fn the_statement_of_the_blocks_hands_out_the_start_of_each_text_only() {
    // The longest text that the index stores, 64 KiB: the statement hands out one byte
    // more than the largest preview, so the page never holds the whole text.
    let mut index = TestIndex::new();
    let session = bare_session(&mut index);
    let id = add_message(
        &mut index,
        &session,
        &message(
            None,
            vec![text(&filler(64 * 1024)), text("ab"), NewBlock::default()],
        ),
    );
    let reader = index.reader();
    let mut statement = reader.connection().prepare(BLOCKS_SQL).expect("prepare");
    let prefix = i64::try_from(TEXT_PREFIX).expect("a few kilobytes");
    let lens: Vec<Option<usize>> = statement
        .query_map(named_params! {":message": id, ":prefix": prefix}, |row| {
            Ok(row.get::<_, Option<Vec<u8>>>(4)?.map(|text| text.len()))
        })
        .expect("query")
        .collect::<Result<_, _>>()
        .expect("read the blocks");
    assert_eq!(lens, [Some(TEXT_PREVIEW + 1), Some(2), None]);
}

#[test]
fn blocks_after_the_room_runs_out_are_read_without_their_text() {
    // The room runs out after 10 bytes of the first block. The blocks after it show no
    // tool name and no text, and their text is not read: the bytes that are not text
    // in the second block fail only a page with room for them.
    let mut index = TestIndex::new();
    let session = bare_session(&mut index);
    let blocks = vec![
        text(&filler(20)),
        text("stored"),
        NewBlock {
            kind: "tool_use",
            tool_name: Some("Bash".to_owned()),
            ..NewBlock::default()
        },
        NewBlock {
            kind: "thinking",
            truncated: true,
            ..NewBlock::default()
        },
        text(""),
        NewBlock {
            is_error: Some(true),
            ..block("tool_result", "ok")
        },
        NewBlock {
            tool_name: Some(String::new()),
            ..NewBlock::default()
        },
    ];
    let id = add_message(&mut index, &session, &message(None, blocks));
    index
        .writer()
        .execute(RAW_TEXT_SQL, params![id, 1, b"\xff\xfe".as_slice()])
        .expect("store bytes that are not text");
    let budget = MESSAGE_ENVELOPE + BLOCK_ENVELOPE + 10;
    let read = view_within(&index, &request(&session.uuid, None, 1), budget).expect("a page");
    let got: Vec<(Option<String>, bool, Option<bool>)> = read.page.items[0]
        .blocks
        .iter()
        .map(|block| {
            assert_eq!(block.tool_name, None);
            (shown(block), block.truncated, block.is_error)
        })
        .collect();
    assert_eq!(
        got,
        [
            (Some(filler(10)), true, None),
            (None, true, None),
            (None, true, None),
            (None, true, None),
            (None, false, None),
            (None, true, Some(true)),
            (None, false, None),
        ]
    );
    let roomy = view_within(&index, &request(&session.uuid, None, 1), PAGE_BUDGET);
    assert_eq!(roomy, Err(QueryError::Unexpected));
}

#[test]
fn a_message_counts_its_blocks_read_without_text_too() {
    // The first message of a page with room for 10 bytes of text: it counts its
    // envelope, the envelopes of its three blocks and the 10 bytes shown, though the
    // last two blocks are read without their text.
    let mut index = TestIndex::new();
    let session = bare_session(&mut index);
    let blocks = vec![text(&filler(20)), text("b"), text("c")];
    let id = add_message(&mut index, &session, &message(None, blocks));
    let reader = index.reader();
    let conn = reader.connection();
    let mut statement = conn.prepare_cached(BLOCKS_SQL).expect("prepare");
    let mut read = MessageView {
        id,
        role: Role::User,
        ts: None,
        is_sidechain: false,
        is_meta: false,
        is_compact_summary: false,
        blocks: Vec::new(),
    };
    let left = MESSAGE_ENVELOPE + BLOCK_ENVELOPE + 10;
    let used = add_blocks(conn, &mut statement, &mut read, (left, true)).expect("the blocks");
    assert_eq!(used, Some(149 + 3 * 106 + 10));
    let shown_texts: Vec<Option<String>> = read.blocks.iter().map(shown).collect();
    assert_eq!(shown_texts, [Some(filler(10)), None, None]);
}

#[test]
fn text_is_cut_at_eight_kib_on_a_character_boundary() {
    cut_at_the_preview("text", TEXT_PREVIEW);
}

#[test]
fn tool_results_are_cut_at_two_kib() {
    cut_at_the_preview("tool_result", RESULT_PREVIEW);
}

#[test]
fn tool_input_is_cut_at_four_kib_only() {
    // The index stores at most 4 KiB of the input of a tool call, so a stored input is
    // shown whole.
    cut_at_the_preview("tool_use", INPUT_PREVIEW);
}

/// Checks that the text of a block of `kind` is shown whole up to `preview` bytes and
/// cut past it, on a character boundary, with characters of one to four bytes on the
/// limit.
fn cut_at_the_preview(kind: &'static str, preview: usize) {
    let mut index = TestIndex::new();
    let session = bare_session(&mut index);
    let mut cases: Vec<(String, usize, bool)> = vec![
        (filler(preview - 1), preview - 1, false),
        (filler(preview), preview, false),
        (filler(preview + 1), preview, true),
        (filler(3 * preview), preview, true),
    ];
    for wide in ["\u{e9}", "\u{20ac}", "\u{1f600}"] {
        for start in preview + 1 - wide.len()..preview {
            let text = format!("{}{wide}b", filler(start));
            cases.push((text, start, true));
        }
        let ends_on_the_limit = format!("{}{wide}", filler(preview - wide.len()));
        cases.push((ends_on_the_limit, preview, false));
    }
    let blocks: Vec<NewBlock> = cases.iter().map(|(text, ..)| block(kind, text)).collect();
    add_message(&mut index, &session, &message(None, blocks));
    let read = view(&index, &request(&session.uuid, None, 1)).expect("a page");
    for (block, (text, shown_len, cut)) in read.page.items[0].blocks.iter().zip(&cases) {
        let shown_text = shown(block).expect("text");
        assert_eq!(shown_text, text[..*shown_len], "{kind}: {}", text.len());
        assert_eq!(block.truncated, *cut, "{kind}: {}", text.len());
    }
}

#[test]
fn stored_truncation_is_kept() {
    let mut index = TestIndex::new();
    let session = bare_session(&mut index);
    let blocks = vec![
        NewBlock {
            truncated: true,
            ..text("short")
        },
        NewBlock {
            truncated: true,
            ..NewBlock::default()
        },
        NewBlock {
            kind: "tool_result",
            truncated: true,
            is_error: Some(false),
            ..NewBlock::default()
        },
        text("short"),
    ];
    add_message(&mut index, &session, &message(None, blocks));
    let read = view(&index, &request(&session.uuid, None, 1)).expect("a page");
    let flags: Vec<(Option<String>, bool)> = read.page.items[0]
        .blocks
        .iter()
        .map(|block| (shown(block), block.truncated))
        .collect();
    assert_eq!(
        flags,
        [
            (Some("short".to_owned()), true),
            (None, true),
            (None, true),
            (Some("short".to_owned()), false),
        ]
    );
}

#[test]
fn stored_text_is_returned_byte_for_byte() {
    let mut index = TestIndex::new();
    let session = bare_session(&mut index);
    let texts = [
        "<system-reminder>kept as stored</system-reminder> and after",
        "line\r\nnext\ttab \\n escaped\\u{3a} \u{2028} \u{0}",
        "  leading and trailing white space  ",
        "\u{1f600}\u{20ac}\u{e9}",
    ];
    let blocks: Vec<NewBlock> = texts
        .iter()
        .map(|text| block("tool_result", text))
        .collect();
    add_message(&mut index, &session, &message(None, blocks));
    let read = view(&index, &request(&session.uuid, None, 1)).expect("a page");
    let shown_texts: Vec<Option<String>> = read.page.items[0].blocks.iter().map(shown).collect();
    let expected: Vec<Option<String>> = texts.iter().map(|text| Some((*text).to_owned())).collect();
    assert_eq!(shown_texts, expected);
}

#[test]
fn a_reminder_only_message_comes_with_an_empty_text_block() {
    // The index drops reminders from stored text, so a user line that holds a reminder
    // only is stored as a text block without text.
    let mut index = TestIndex::new();
    let session = bare_session(&mut index);
    let id = add_message(
        &mut index,
        &session,
        &message(Some(1), vec![NewBlock::default()]),
    );
    let read = view(&index, &request(&session.uuid, None, 1)).expect("a page");
    assert_eq!(
        serde_json::to_value(&read.page.items).expect("serializes"),
        json!([{
            "id": id, "role": "user", "ts": 1, "is_sidechain": false, "is_meta": false,
            "is_compact_summary": false,
            "blocks": [{"index": 0, "kind": "text", "text": null, "truncated": false,
                        "tool_name": null, "is_error": null}],
        }])
    );
}

#[test]
fn flags_and_roles_pass_through() {
    let mut index = TestIndex::new();
    let session = bare_session(&mut index);
    let mut messages = Vec::new();
    for flags in 0..8_u8 {
        for (kind, role) in [("user", Role::User), ("assistant", Role::Assistant)] {
            let new = NewMessage {
                kind,
                role: Some(kind),
                ts: Some(i64::from(flags)),
                is_sidechain: flags & 1 != 0,
                is_meta: flags & 2 != 0,
                is_compact_summary: flags & 4 != 0,
                ..NewMessage::default()
            };
            messages.push((new, role));
        }
    }
    let news: Vec<NewMessage> = messages.iter().map(|(new, _)| new.clone()).collect();
    add_messages(&mut index, &session, &news);
    let read = view(&index, &request(&session.uuid, None, MESSAGE_PAGE_MAX)).expect("a page");
    let got: Vec<(Role, bool, bool, bool)> = read
        .page
        .items
        .iter()
        .map(|m| (m.role, m.is_sidechain, m.is_meta, m.is_compact_summary))
        .collect();
    let want: Vec<(Role, bool, bool, bool)> = messages
        .iter()
        .map(|(m, role)| (*role, m.is_sidechain, m.is_meta, m.is_compact_summary))
        .collect();
    assert_eq!(got, want);
}

#[test]
fn every_block_kind_maps() {
    let mut index = TestIndex::new();
    let session = bare_session(&mut index);
    let kinds = [
        ("text", BlockKind::Text, true),
        ("tool_use", BlockKind::ToolUse, true),
        ("tool_result", BlockKind::ToolResult, true),
        ("thinking", BlockKind::Thinking, false),
        ("redacted_thinking", BlockKind::RedactedThinking, false),
        ("image", BlockKind::Image, false),
        ("document", BlockKind::Document, false),
        ("title", BlockKind::Title, true),
        ("other", BlockKind::Other, false),
    ];
    let blocks: Vec<NewBlock> = kinds
        .iter()
        .map(|(name, ..)| NewBlock {
            tool_name: Some(format!("tool of {name}")),
            ..block(name, "stored")
        })
        .collect();
    add_message(&mut index, &session, &message(None, blocks));
    let read = view(&index, &request(&session.uuid, None, 1)).expect("a page");
    let blocks = &read.page.items[0].blocks;
    assert_eq!(blocks.len(), kinds.len());
    for ((name, kind, shows), (n, block)) in kinds.iter().zip((0..).zip(blocks)) {
        assert_eq!(block.index, n);
        assert_eq!(block.kind, *kind, "{name}");
        // A kind whose text is not shown marks the text it leaves out.
        let expected = shows.then(|| "stored".to_owned());
        assert_eq!(shown(block), expected, "{name}");
        assert_eq!(block.truncated, !shows, "{name}");
        let tool = serde_json::to_value(&block.tool_name).expect("serializes");
        assert_eq!(tool, json!(format!("tool of {name}")), "{name}");
    }
}

#[test]
fn values_a_message_cannot_have_are_unexpected() {
    let breakages = [
        "UPDATE messages SET role = NULL",
        "UPDATE messages SET role = 'system'",
        "UPDATE messages SET role = 'User'",
        "UPDATE content_blocks SET block_index = -1",
        "UPDATE content_blocks SET block_index = 4294967296",
        "UPDATE content_blocks SET block_index = 4096",
        "UPDATE content_blocks SET text = CAST(x'61ff62' AS TEXT)",
        "PRAGMA ignore_check_constraints = 1; UPDATE content_blocks SET kind = 'Text'",
    ];
    for sql in breakages {
        let mut index = TestIndex::new();
        let session = bare_session(&mut index);
        add_message(&mut index, &session, &message(None, vec![text("a")]));
        index.writer().execute_batch(sql).expect("break a row");
        assert_eq!(
            view(&index, &request(&session.uuid, None, 1)),
            Err(QueryError::Unexpected),
            "{sql}"
        );
    }
}

#[test]
fn cursors_of_another_session_or_list_are_refused() {
    let mut index = TestIndex::new();
    let one = bare_session(&mut index);
    let two = bare_session(&mut index);
    let agent = add_agent_session(&mut index, &one, AGENT);
    for session in [&one, &two, &agent] {
        add_messages(
            &mut index,
            session,
            &[message(None, Vec::new()), message(Some(1), Vec::new())],
        );
    }
    let ask = |session: &TestSession, agent_id: Option<&str>, cursor: Option<Cursor>| {
        view(
            &index,
            &SessionRequest {
                agent_id: agent_id.map(str::to_owned),
                ..request(&session.uuid, cursor, 1)
            },
        )
    };
    let lists = [(&one, None), (&two, None), (&one, Some(AGENT))];
    for (n, (session, agent_id)) in lists.iter().enumerate() {
        let cursor = ask(session, *agent_id, None)
            .expect("a page")
            .page
            .next_cursor
            .expect("a cursor");
        for (m, (other, other_agent)) in lists.iter().enumerate() {
            let next = ask(other, *other_agent, Some(cursor.clone()));
            if n == m {
                assert_eq!(next.expect("a page").page.items.len(), 1);
            } else {
                assert_eq!(next, Err(QueryError::InvalidCursor), "{n} in {m}");
            }
        }
    }
    let garbage = [
        String::new(),
        CANARY.to_owned(),
        format!("S1._._.N.{}", one.row),
        format!("M1.{}.N.01", one.row),
        format!("M1.{}.T.1", one.row),
        format!("M2.{}.N.1", one.row),
    ];
    for text in garbage {
        let refused = ask(&one, None, Some(Cursor::new(text.clone())));
        assert_eq!(refused, Err(QueryError::InvalidCursor), "{text:?}");
    }
}

#[test]
fn a_session_deleted_between_pages_is_not_found() {
    let mut index = TestIndex::new();
    let session = bare_session(&mut index);
    add_messages(
        &mut index,
        &session,
        &[message(Some(1), Vec::new()), message(Some(2), Vec::new())],
    );
    let first = view(&index, &request(&session.uuid, None, 1)).expect("a page");
    index
        .writer()
        .execute(DELETE_SESSION_SQL, [session.row])
        .expect("delete the session");
    let next = view(&index, &request(&session.uuid, first.page.next_cursor, 1));
    assert_eq!(next, Err(QueryError::NotFound));
}

#[test]
fn a_session_added_again_between_pages_refuses_the_old_cursor() {
    // The session added again takes a new row id, as a session with a higher one is
    // left: the cursor names the row id of the deleted one.
    let mut index = TestIndex::new();
    let session = bare_session(&mut index);
    bare_session(&mut index);
    add_messages(
        &mut index,
        &session,
        &[message(Some(1), Vec::new()), message(Some(2), Vec::new())],
    );
    let first = view(&index, &request(&session.uuid, None, 1)).expect("a page");
    index
        .writer()
        .execute(DELETE_SESSION_SQL, [session.row])
        .expect("delete the session");
    index
        .writer()
        .query_row(
            ADD_AGENT_SESSION_SQL,
            params![session.uuid, "", session.file],
            |_| Ok(()),
        )
        .expect("add the session again");
    let next = view(&index, &request(&session.uuid, first.page.next_cursor, 1));
    assert_eq!(next, Err(QueryError::InvalidCursor));
}

#[test]
fn a_session_gone_between_pages_is_flagged_on_the_next_page() {
    let mut index = TestIndex::new();
    let session = bare_session(&mut index);
    let ids = add_messages(
        &mut index,
        &session,
        &[message(Some(1), Vec::new()), message(Some(2), Vec::new())],
    );
    let first = view(&index, &request(&session.uuid, None, 1)).expect("a page");
    assert!(!first.header.source_gone);
    index
        .writer()
        .execute(GONE_SQL, [session.row])
        .expect("mark the session gone");
    let next = view(&index, &request(&session.uuid, first.page.next_cursor, 1)).expect("a page");
    assert!(next.header.source_gone);
    assert_eq!(next.page.items[0].id, ids[1]);
}

#[test]
fn messages_added_or_deleted_between_pages() {
    let mut index = TestIndex::new();
    let session = bare_session(&mut index);
    let ids = add_messages(
        &mut index,
        &session,
        &[
            message(None, Vec::new()),
            message(Some(10), Vec::new()),
            message(Some(20), Vec::new()),
            message(Some(30), Vec::new()),
            message(Some(40), Vec::new()),
        ],
    );
    let first = view(&index, &request(&session.uuid, None, 3)).expect("a page");
    let first_ids: Vec<i64> = first.page.items.iter().map(|m| m.id).collect();
    assert_eq!(first_ids, ids[..3]);
    // Before the cursor: a message without a time, one at an earlier time, one at the
    // time of the cursor with a lower row id. After it: one at a later time, one at the
    // time of the cursor with a higher row id. The last message shown and one not shown
    // yet are deleted.
    let before = [
        NewMessage {
            id: Some(-5),
            ..message(Some(20), Vec::new())
        },
        message(None, Vec::new()),
        message(Some(15), Vec::new()),
    ];
    add_messages(&mut index, &session, &before);
    let after = add_messages(
        &mut index,
        &session,
        &[message(Some(35), Vec::new()), message(Some(20), Vec::new())],
    );
    for id in [ids[2], ids[3]] {
        index
            .writer()
            .execute(DELETE_MESSAGE_SQL, [id])
            .expect("delete a message");
    }
    let mut cursor = first.page.next_cursor;
    let mut rest = Vec::new();
    for _ in 0..MOST_PAGES {
        let read = view(&index, &request(&session.uuid, cursor, 1)).expect("a page");
        rest.extend(read.page.items.iter().map(|m| m.id));
        cursor = read.page.next_cursor;
        if cursor.is_none() {
            break;
        }
    }
    assert_eq!(rest, [after[1], after[0], ids[4]]);
}

#[test]
fn writes_between_pages_never_repeat_a_message() {
    for seed in 0..WRITE_SEEDS {
        let mut rng = SplitMix64::new(seed);
        let mut index = TestIndex::new();
        let session = bare_session(&mut index);
        let count = rng.below(MOST_WRITE_MESSAGES + 1);
        let messages: Vec<NewMessage> = (0..count)
            .map(|_| message(random_time(&mut rng), Vec::new()))
            .collect();
        let at_start = add_messages(&mut index, &session, &messages);
        let limit = rng.below(MOST_WRITE_LIMIT) + 1;
        let mut shown_ids = BTreeSet::new();
        let mut touched = BTreeSet::new();
        let mut cursor = None;
        let mut after: Option<(Option<i64>, i64)> = None;
        let mut ended = false;
        let mut next_id = FRESH_ROW_ID;
        for _ in 0..MOST_PAGES {
            let now = stored_times(&mut index, &session);
            let read = view(
                &index,
                &request(
                    &session.uuid,
                    cursor.take(),
                    u32::try_from(limit).expect("small"),
                ),
            )
            .expect("a page");
            let read_ids: Vec<i64> = read.page.items.iter().map(|m| m.id).collect();
            assert_eq!(read_ids, expected_after(&now, after, limit), "seed {seed}");
            for id in &read_ids {
                assert!(shown_ids.insert(*id), "seed {seed}: a message shows twice");
            }
            let Some(next) = read.page.next_cursor else {
                ended = true;
                break;
            };
            let last = *read_ids.last().expect("a full page");
            after = Some((now[&last], last));
            cursor = Some(next);
            touched.extend(write_between_pages(
                &mut rng,
                &mut index,
                &session,
                (last, &mut next_id),
            ));
        }
        assert!(ended, "seed {seed}: the pages do not end");
        for id in at_start {
            if !touched.contains(&id) {
                assert!(
                    shown_ids.contains(&id),
                    "seed {seed}: a message left alone is missing"
                );
            }
        }
    }
}

/// Seeds of the test that writes between pages, and the size of its sessions.
const WRITE_SEEDS: u64 = 60;
const MOST_WRITE_MESSAGES: usize = 40;
const MOST_WRITE_LIMIT: usize = 6;
/// Most writes between two pages, and their kinds: a new message, the deletion of a
/// message, the deletion of the last message shown.
const MOST_WRITES: usize = 3;
const WRITE_KINDS: usize = 3;
/// Times of random messages: few, so that many messages share one, the extremes among
/// them.
const TIMES: [i64; 6] = [i64::MIN, -3, 0, 5, 1_700_000_000_000, i64::MAX];
/// Chance, in percent, that a random message has no time.
const UNTIMED_PERCENT: u64 = 25;
/// The first row id of the messages added between pages, above those added before.
const FRESH_ROW_ID: i64 = 1_000_000;
const MESSAGE_TIMES_SQL: &str = "SELECT id, ts FROM messages WHERE session_id = ?1";

fn random_time(rng: &mut SplitMix64) -> Option<i64> {
    (!rng.chance(UNTIMED_PERCENT)).then(|| *rng.pick(&TIMES))
}

/// The messages of `session` now: row id to time.
fn stored_times(index: &mut TestIndex, session: &TestSession) -> BTreeMap<i64, Option<i64>> {
    let conn = index.writer();
    let mut statement = conn.prepare(MESSAGE_TIMES_SQL).expect("prepare");
    statement
        .query_map([session.row], |row| Ok((row.get(0)?, row.get(1)?)))
        .expect("query")
        .collect::<Result<_, _>>()
        .expect("read the messages")
}

/// Where a message goes in the view: those without a time first by row id, then those
/// with one by time and row id.
fn view_key(ts: Option<i64>, id: i64) -> (bool, Option<i64>, i64) {
    (ts.is_some(), ts, id)
}

/// The first `limit` row ids after `after` among `messages`.
fn expected_after(
    messages: &BTreeMap<i64, Option<i64>>,
    after: Option<(Option<i64>, i64)>,
    limit: usize,
) -> Vec<i64> {
    let mut rest: Vec<(i64, Option<i64>)> = messages
        .iter()
        .map(|(id, ts)| (*id, *ts))
        .filter(|(id, ts)| {
            after.is_none_or(|(after_ts, after_id)| {
                view_key(*ts, *id) > view_key(after_ts, after_id)
            })
        })
        .collect();
    rest.sort_by_key(|(id, ts)| view_key(*ts, *id));
    rest.into_iter().take(limit).map(|(id, _)| id).collect()
}

/// Changes the messages of `session` between two pages, as the writer may: adds one,
/// deletes one, or deletes the last one shown. Returns the row ids changed or added.
/// A new message takes `next_id`, an id no message had before: SQLite gives a new row
/// the id after the highest one, which can be the id of a deleted message.
fn write_between_pages(
    rng: &mut SplitMix64,
    index: &mut TestIndex,
    session: &TestSession,
    (last_shown, next_id): (i64, &mut i64),
) -> Vec<i64> {
    let ids: Vec<i64> = stored_times(index, session).into_keys().collect();
    let mut touched = Vec::new();
    for _ in 0..rng.below(MOST_WRITES + 1) {
        let kind = rng.below(WRITE_KINDS);
        if kind == 0 || ids.is_empty() {
            let new = NewMessage {
                id: Some(*next_id),
                ..message(random_time(rng), Vec::new())
            };
            *next_id += 1;
            touched.push(add_message(index, session, &new));
            continue;
        }
        let id = if kind == 1 {
            *rng.pick(&ids)
        } else {
            last_shown
        };
        index
            .writer()
            .execute(DELETE_MESSAGE_SQL, [id])
            .expect("delete a message");
        touched.push(id);
    }
    touched
}

/// Seeds of the test that pages through random sessions.
const SEEDS: u64 = 200;
/// Most messages of a random session, and most blocks of a random message.
const MOST_MESSAGES: usize = 30;
const MOST_BLOCKS: usize = 4;
/// Kinds of random blocks.
const KINDS: [&str; 9] = [
    "text",
    "tool_use",
    "tool_result",
    "thinking",
    "redacted_thinking",
    "image",
    "document",
    "title",
    "other",
];
/// Limits that random pages often take: the smallest, small ones and the largest.
const LIMITS: [u32; 5] = [1, 2, 3, 7, MESSAGE_PAGE_MAX];
/// Chance, in percent, that random pages take one of [`LIMITS`].
const LISTED_LIMIT_PERCENT: u64 = 50;
/// Budgets that random pages take besides small random ones.
const BUDGETS: [usize; 3] = [0, 1, PAGE_BUDGET];
/// Chance, in percent, that random pages take one of [`BUDGETS`].
const LISTED_BUDGET_PERCENT: u64 = 20;
/// Most bytes of a small random budget.
const MOST_BUDGET: usize = 20_000;
/// Chances, in percent, of a random block: without text, with a stored cut, with text
/// of a length around a preview limit; of a random message: a flag set, assistant.
const NO_TEXT_PERCENT: u64 = 20;
const STORED_CUT_PERCENT: u64 = 10;
const LONG_TEXT_PERCENT: u64 = 15;
const FLAG_PERCENT: u64 = 20;
const ASSISTANT_PERCENT: u64 = 50;
/// Most bytes of a short random text, and how far around a preview limit a long one
/// ends.
const MOST_SHORT_TEXT: usize = 40;
const LONG_SPREAD: usize = 8;
/// Characters of random text, of one to four bytes.
const CHARACTERS: [&str; 9] = [
    "a",
    "b",
    "\u{e9}",
    "\u{20ac}",
    "\u{1f600}",
    "\"",
    "\\",
    "\n",
    "\u{1}",
];
/// Row ids at the ends of their range, which random messages may take.
const EXTREME_ROW_IDS: [i64; 6] = [i64::MIN, i64::MIN + 1, -1, 0, i64::MAX - 1, i64::MAX];
/// Chance, in percent, that a random session gives a message each id of
/// [`EXTREME_ROW_IDS`].
const EXTREME_ROW_ID_PERCENT: u64 = 20;
/// Chance, in percent, that a random message belongs to another session, or is a
/// title record.
const OTHER_SESSION_PERCENT: u64 = 10;
const TITLE_PERCENT: u64 = 5;

/// Random text of about `len` bytes, of characters of one to four bytes.
fn random_text(rng: &mut SplitMix64, len: usize) -> String {
    let mut text = String::new();
    while text.len() < len {
        text.push_str(rng.pick(&CHARACTERS));
    }
    text
}

fn random_block(rng: &mut SplitMix64) -> NewBlock {
    let kind = *rng.pick(&KINDS);
    let text = (!rng.chance(NO_TEXT_PERCENT)).then(|| {
        let len = if rng.chance(LONG_TEXT_PERCENT) {
            let limit = *rng.pick(&[TEXT_PREVIEW, INPUT_PREVIEW, RESULT_PREVIEW]);
            limit + rng.below(2 * LONG_SPREAD) - LONG_SPREAD
        } else {
            rng.below(MOST_SHORT_TEXT) + 1
        };
        random_text(rng, len)
    });
    NewBlock {
        kind,
        text,
        truncated: rng.chance(STORED_CUT_PERCENT),
        tool_name: (kind == "tool_use").then(|| random_tool_name(rng)),
        is_error: (kind == "tool_result").then(|| rng.chance(PERCENT_HALF)),
    }
}

/// Half the chances.
const PERCENT_HALF: u64 = 50;
/// Chance, in percent, that a random tool name ends a few bytes around its limit.
const LONG_NAME_PERCENT: u64 = 30;

fn random_tool_name(rng: &mut SplitMix64) -> String {
    if rng.chance(LONG_NAME_PERCENT) {
        let len = TOOL_NAME_MAX + rng.below(2 * LONG_SPREAD) - LONG_SPREAD;
        return random_text(rng, len);
    }
    format!("tool-{}", rng.below(3))
}

fn random_message(rng: &mut SplitMix64) -> NewMessage {
    let (kind, role) = if rng.chance(ASSISTANT_PERCENT) {
        ("assistant", "assistant")
    } else {
        ("user", "user")
    };
    NewMessage {
        id: None,
        kind,
        role: Some(role),
        ts: random_time(rng),
        is_sidechain: rng.chance(FLAG_PERCENT),
        is_meta: rng.chance(FLAG_PERCENT),
        is_compact_summary: rng.chance(FLAG_PERCENT),
        blocks: (0..rng.below(MOST_BLOCKS + 1))
            .map(|_| random_block(rng))
            .collect(),
    }
}

/// Fills a session of a new index with random messages, some of them at row ids at the
/// ends of their range, between messages of another session and title records; returns
/// the messages of the session with their row ids.
fn random_session(rng: &mut SplitMix64) -> (TestIndex, TestSession, Vec<(i64, NewMessage)>) {
    let mut index = TestIndex::new();
    let project = index.add_project("/work/random", "random");
    let titled = NewSession {
        project_id: Some(project),
        cwd: Some("/work/random".to_owned()),
        title: Some("a title".to_owned()),
        first_ts: Some(1),
        last_ts: Some(2),
        ..NewSession::default()
    };
    let session = add_session(&mut index, titled);
    let other = bare_session(&mut index);
    let mut extremes: Vec<i64> = EXTREME_ROW_IDS
        .into_iter()
        .filter(|_| rng.chance(EXTREME_ROW_ID_PERCENT))
        .collect();
    index.writer().execute_batch(BEGIN_SQL).expect("begin");
    let mut added = Vec::new();
    for _ in 0..rng.below(MOST_MESSAGES + 1) {
        let mut new = random_message(rng);
        if rng.chance(OTHER_SESSION_PERCENT) {
            add_message(&mut index, &other, &new);
            continue;
        }
        if rng.chance(TITLE_PERCENT) {
            new.kind = "ai-title";
            new.role = None;
            new.ts = None;
            add_message(&mut index, &session, &new);
            continue;
        }
        new.id = extremes.pop();
        added.push((add_message(&mut index, &session, &new), new));
    }
    index.writer().execute_batch(COMMIT_SQL).expect("commit");
    (index, session, added)
}

fn random_limit(rng: &mut SplitMix64) -> u32 {
    if rng.chance(LISTED_LIMIT_PERCENT) {
        return *rng.pick(&LIMITS);
    }
    let below = rng.below(usize::try_from(MESSAGE_PAGE_MAX).expect("small"));
    u32::try_from(below + 1).expect("small")
}

fn random_budget(rng: &mut SplitMix64) -> usize {
    if rng.chance(LISTED_BUDGET_PERCENT) {
        return *rng.pick(&BUDGETS);
    }
    rng.below(MOST_BUDGET + 1)
}

#[test]
fn message_pages_concatenate_to_the_full_view() {
    for seed in 0..SEEDS {
        let mut rng = SplitMix64::new(seed);
        let (index, session, added) = random_session(&mut rng);
        let refs: Vec<(i64, &NewMessage)> = added.iter().map(|(id, new)| (*id, new)).collect();
        let ordered = in_view_order(&refs);
        let limit = random_limit(&mut rng);
        let budget = random_budget(&mut rng);
        let case = format!("seed {seed}, limit {limit}, budget {budget}");
        let read = pages(&index, &session.uuid, limit, budget);
        let size = usize::try_from(limit).expect("small");
        assert_eq!(read, expected_pages(&ordered, size, budget), "{case}");
        // The pages hold every message once, in the order of the view, and each one
        // whole but the first of a page, which the budget may cut.
        let ids: Vec<i64> = read.concat().iter().map(|message| message.id).collect();
        let want: Vec<i64> = ordered.iter().map(|(id, _)| *id).collect();
        assert_eq!(ids, want, "{case}");
        for page in &read {
            for (n, message) in page.iter().enumerate() {
                let (_, new) = ordered
                    .iter()
                    .find(|(id, _)| *id == message.id)
                    .expect("a message");
                let (whole, counted) = expected_message(message.id, new, None);
                if n > 0 || counted <= budget {
                    assert_eq!(message, &whole, "{case}");
                }
            }
        }
    }
}

/// Changes the text of every block.
const CHANGE_TEXT_SQL: &str = "UPDATE content_blocks SET text = 'after'";
/// Adds a message with a time and a block to the session with the row id 1, whose
/// transcript has the row id 1.
const ADD_TIMED_MESSAGE_SQL: &str = "INSERT INTO messages (session_id, file_id, line_no, \
     byte_offset, byte_len, type, role, ts) VALUES (1, 1, 1, 1000, 1, 'user', 'user', 5)";

/// True when SQLite prepares a statement that reads the role of messages, as each
/// statement of a part of the messages does.
fn reads_roles(action: &AuthAction<'_>) -> bool {
    matches!(
        action,
        AuthAction::Read {
            table_name: "messages",
            column_name: "role"
        }
    )
}

/// True when SQLite prepares a statement that reads the positions of blocks, as the
/// statement of the blocks does.
fn reads_block_positions(action: &AuthAction<'_>) -> bool {
    matches!(
        action,
        AuthAction::Read {
            table_name: "content_blocks",
            column_name: "block_index"
        }
    )
}

/// The texts of a page.
fn texts(read: &SessionView) -> Vec<Option<String>> {
    read.page
        .items
        .iter()
        .flat_map(|message| &message.blocks)
        .map(shown)
        .collect()
}

#[test]
fn the_blocks_come_from_the_state_of_the_header_and_the_messages() {
    // The text is changed after the messages are read and before their blocks are: a
    // page read from one state of the index shows the text from before.
    let mut index = TestIndex::new();
    let session = bare_session(&mut index);
    add_message(&mut index, &session, &message(None, vec![text("before")]));
    let mut conn = index.own_connection(OpenFlags::SQLITE_OPEN_READ_ONLY);
    let writer = index.own_connection(OpenFlags::SQLITE_OPEN_READ_WRITE);
    write_while_preparing(&mut conn, writer, reads_block_positions, 1, CHANGE_TEXT_SQL);
    let read = get_session(&conn, &request(&session.uuid, None, 5)).expect("a page");
    assert!(conn.is_autocommit(), "a transaction was left open");
    assert_eq!(texts(&read), [Some("before".to_owned())]);
    let after = view(&index, &request(&session.uuid, None, 5)).expect("a page");
    assert_eq!(
        texts(&after),
        [Some("after".to_owned())],
        "the text was not changed"
    );
}

#[test]
fn both_parts_of_the_messages_come_from_one_state_of_the_index() {
    // A message with a time is added after the part without a time is read and before
    // the part with a time is: a page read from one state of the index does not show it.
    let mut index = TestIndex::new();
    let session = bare_session(&mut index);
    assert_eq!((session.row, session.file), (1, 1));
    let untimed = add_message(&mut index, &session, &message(None, Vec::new()));
    let mut conn = index.own_connection(OpenFlags::SQLITE_OPEN_READ_ONLY);
    let writer = index.own_connection(OpenFlags::SQLITE_OPEN_READ_WRITE);
    write_while_preparing(&mut conn, writer, reads_roles, 2, ADD_TIMED_MESSAGE_SQL);
    let read = get_session(&conn, &request(&session.uuid, None, 5)).expect("a page");
    assert!(conn.is_autocommit(), "a transaction was left open");
    let ids: Vec<i64> = read.page.items.iter().map(|m| m.id).collect();
    assert_eq!(ids, [untimed]);
    let after = page_ids(&index, &session.uuid, 5, PAGE_BUDGET).concat();
    assert_eq!(after.len(), 2, "the message was not added");
}

/// How the statements of the view find their rows, in the order of
/// [`the_view_walks_its_indexes_in_order`]: each by the index that holds them in the
/// order of the view, so that no step sorts and none reads a whole table.
const SESSION_VIEW_STEPS: [&str; 7] = [
    "SEARCH sessions USING INDEX sqlite_autoindex_sessions_1 (session_uuid=? AND agent_id=?)",
    "SEARCH messages USING INDEX messages_session_order (session_id=? AND ts=?)",
    "SEARCH messages USING INDEX messages_session_order (session_id=? AND ts=? AND id>?)",
    "SEARCH messages USING INDEX messages_session_order (session_id=? AND ts>?)",
    "SEARCH messages USING INDEX messages_session_order (session_id=? AND ts>?)",
    "SEARCH content_blocks USING INDEX sqlite_autoindex_content_blocks_1 (message_id=?)",
    "SEARCH content_blocks USING INDEX sqlite_autoindex_content_blocks_1 \
     (message_id=? AND block_index>?)",
];

#[test]
fn the_view_walks_its_indexes_in_order() {
    let (uuid, agent, session, ts, id, limit, message, prefix) =
        ("u", "", 1_i64, 5_i64, 10_i64, 201_i64, 3_i64, 8193_i64);
    let plans = [
        query_plan(HEADER_SQL, &[(":uuid", &uuid), (":agent", &agent)]),
        query_plan(
            UNTIMED_FIRST_SQL,
            &[(":session", &session), (":limit", &limit)],
        ),
        query_plan(
            UNTIMED_SQL,
            &[(":session", &session), (":id", &id), (":limit", &limit)],
        ),
        query_plan(
            TIMED_FIRST_SQL,
            &[(":session", &session), (":limit", &limit)],
        ),
        query_plan(
            TIMED_SQL,
            &[
                (":session", &session as &dyn ToSql),
                (":ts", &ts),
                (":id", &id),
                (":limit", &limit),
            ],
        ),
        query_plan(BLOCKS_SQL, &[(":message", &message), (":prefix", &prefix)]),
        query_plan(BARE_BLOCKS_SQL, &[(":message", &message), (":after", &id)]),
    ];
    for (plan, step) in plans.iter().zip(SESSION_VIEW_STEPS) {
        assert_eq!(plan, &[step]);
    }
}

/// Drops the index of the messages of a session, and makes the table of blocks again
/// without its indexes.
/// Puts the messages of a session and the blocks of a message in indexes of the reverse
/// order of their row ids and positions in place of those of the order of the view.
const REVERSE_VIEW_INDEXES_SQL: &str = "DROP INDEX messages_session_order; \
     CREATE INDEX messages_reversed ON messages(session_id, ts, id DESC); \
     CREATE TABLE blocks_copy AS SELECT * FROM content_blocks; DROP TABLE content_blocks; \
     ALTER TABLE blocks_copy RENAME TO content_blocks; \
     CREATE INDEX blocks_reversed ON content_blocks(message_id, block_index DESC);";
const ADD_BARE_ROWS_SQL: &str = "INSERT INTO sources (id, root_path, origin, added_at) \
     VALUES (1, '/r', 'user', 0); \
     INSERT INTO files (id, source_id, rel_path, kind) VALUES (1, 1, 'p/1.jsonl', 'main'); \
     INSERT INTO sessions (id, session_uuid, file_id) \
     VALUES (1, '00000000-0000-4000-8000-000000000001', 1);";
const ADD_BARE_MESSAGE_SQL: &str = "INSERT INTO messages (id, session_id, file_id, line_no, \
     byte_offset, byte_len, type, role, ts) VALUES (?1, 1, 1, 1, ?1, 1, 'user', 'user', ?2)";
const ADD_BARE_BLOCK_SQL: &str = "INSERT INTO content_blocks (message_id, block_index, kind, \
     session_id, text, truncated) VALUES (?1, ?2, 'text', 1, ?3, 0)";
const BARE_SESSION: &str = "00000000-0000-4000-8000-000000000001";

#[test]
fn the_order_comes_from_the_statements_not_from_the_indexes() {
    // With indexes that hold row ids and block positions in reverse, SQLite returns the
    // order of the view only as far as the statements ask for it. Times fall as row ids
    // rise, two messages share a time, and blocks are added last first.
    let mut conn = Connection::open_in_memory().expect("a database in memory");
    migrate(&mut conn).expect("migration");
    conn.execute_batch(REVERSE_VIEW_INDEXES_SQL)
        .expect("reverse the indexes");
    conn.execute_batch(ADD_BARE_ROWS_SQL)
        .expect("add a session");
    let times = [Some(9), None, Some(7), Some(7), None, Some(3)];
    for (id, ts) in (1_i64..).zip(times) {
        conn.execute(ADD_BARE_MESSAGE_SQL, params![id, ts])
            .expect("add a message");
        for index in (0..3_i64).rev() {
            conn.execute(
                ADD_BARE_BLOCK_SQL,
                params![id, index, format!("{id}.{index}")],
            )
            .expect("add a block");
        }
    }
    let want_ids = [2, 5, 6, 3, 4, 1];
    for limit in [1, 2, 6] {
        let mut read = Vec::new();
        let mut cursor = None;
        for _ in 0..MOST_PAGES {
            let page = get_session(&conn, &request(BARE_SESSION, cursor, limit)).expect("a page");
            read.extend(page.page.items);
            cursor = page.page.next_cursor;
            if cursor.is_none() {
                break;
            }
        }
        let ids: Vec<i64> = read.iter().map(|message| message.id).collect();
        assert_eq!(ids, want_ids, "limit {limit}");
        for message in &read {
            let blocks: Vec<Option<String>> = message.blocks.iter().map(shown).collect();
            let want: Vec<Option<String>> = (0..3)
                .map(|index| Some(format!("{}.{index}", message.id)))
                .collect();
            assert_eq!(blocks, want);
        }
    }
    // Room for one byte of text: the room runs out in the first block, and the blocks
    // after it come from the statement that does not read their text.
    let budget = MESSAGE_ENVELOPE + BLOCK_ENVELOPE + 1;
    let read = read_view(&conn, &request(BARE_SESSION, None, 1), budget).expect("a page");
    let indexes: Vec<u32> = read.page.items[0]
        .blocks
        .iter()
        .map(|block| block.index)
        .collect();
    assert_eq!(indexes, [0, 1, 2]);
}

#[test]
fn errors_name_no_value_of_the_request() {
    let mut index = TestIndex::new();
    let session = bare_session(&mut index);
    let cursor = Some(Cursor::new(format!("M1.{}.N.{CANARY}/home", session.row)));
    let requests = [
        request(&format!("/home/{CANARY}"), None, 1),
        SessionRequest {
            agent_id: Some(format!("/{CANARY}")),
            ..request(&session.uuid, None, 1)
        },
        request(&session.uuid, cursor, 1),
        request(UNKNOWN_ID, None, 1),
    ];
    for asked in requests {
        let error = view(&index, &asked).expect_err("refused");
        for output in [
            format!("{error:?}"),
            format!("{error:#?}"),
            error.to_string(),
        ] {
            for quoted in [CANARY, "/", "M1", "ffffffff", "SELECT", "sessions"] {
                assert!(!output.contains(quoted), "{output}");
            }
        }
    }
}
