//! Tests of writing the rows of transcript lines into the tables of the index. The
//! transcripts are synthetic. The expected rows are written out by hand, apart from
//! the offsets, lengths and hashes of the lines and the hashes of the stored texts.

use std::convert::Infallible;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use rusqlite::Connection;
use rusqlite::types::Value;
use serde_json::json;

use super::lines::{Halt, LineCounts, LineWriter, ModelIds, int};
use super::rows::{IssueRow, LineRow, MessageRow, RowMapper};
use super::session::{FILL_BLOCK_PROJECTS_SQL, display_name, stored_title};
use crate::index::hash::xxh3;
use crate::index::migrate::migrate;
use crate::index::scan::{Chunk, Piece};
use crate::issue::{IssueCategory, IssueCode, ParseIssue};
use crate::sensitive::Sensitive;
use crate::transcript::FIRST_LINE;

const ADD_SOURCE_SQL: &str =
    "INSERT INTO sources (root_path, origin, added_at) VALUES ('/root', 'default', 0)";
const ADD_FILE_SQL: &str = "INSERT INTO files (source_id, rel_path, kind) VALUES (1, ?1, 'main')";
/// Every message column that the writer binds, ids replaced by what they lead to.
const MESSAGE_ROWS_SQL: &str = "SELECT s.session_uuid, f.rel_path, m.line_no, m.byte_offset, \
     m.byte_len, m.line_hash, m.uuid, m.parent_uuid, m.type, m.role, m.origin_kind, \
     m.is_sidechain, m.is_meta, m.is_compact_summary, m.ts, d.raw_name, m.effort, \
     m.api_message_id, m.request_id, m.in_tok, m.out_tok, m.cw_tok, m.cr_tok, m.stop_reason, \
     m.is_final FROM messages m JOIN sessions s ON s.id = m.session_id \
     JOIN files f ON f.id = m.file_id LEFT JOIN models d ON d.id = m.model_id \
     ORDER BY m.file_id, m.byte_offset";
/// Every block column that the writer binds, ids replaced by what they lead to, and
/// the start and the length of the text.
const BLOCK_ROWS_SQL: &str = "SELECT f.rel_path, m.byte_offset, b.block_index, b.kind, \
     s.session_uuid, p.cwd, b.ts, b.role, b.tool_name, b.tool_use_id, b.is_error, \
     substr(b.text, 1, 16), length(b.text), b.text_len, b.truncated, b.text_hash \
     FROM content_blocks b JOIN messages m ON m.id = b.message_id \
     JOIN files f ON f.id = m.file_id LEFT JOIN sessions s ON s.id = b.session_id \
     LEFT JOIN projects p ON p.id = b.project_id ORDER BY m.file_id, m.byte_offset, \
     b.block_index";
const SESSION_ROWS_SQL: &str = "SELECT s.id, s.session_uuid, s.agent_id, f.rel_path, p.cwd \
     FROM sessions s LEFT JOIN files f ON f.id = s.file_id \
     LEFT JOIN projects p ON p.id = s.project_id ORDER BY s.id";
const MODEL_ROWS_SQL: &str = "SELECT id, raw_name FROM models ORDER BY id";
/// Messages and blocks with a column that the writer leaves alone set otherwise than
/// by default.
const UNBOUND_COLUMNS_SQL: &str = "SELECT (SELECT count(*) FROM messages WHERE subtype \
     IS NOT NULL OR is_copy <> 0 OR carried <> 0 OR usage_key IS NOT NULL OR cw5m_tok IS NOT \
     NULL OR cw1h_tok IS NOT NULL OR speed IS NOT NULL OR service_tier IS NOT NULL OR geo IS \
     NOT NULL OR logged_cost_usd IS NOT NULL OR refusal_category IS NOT NULL OR \
     iterations_json IS NOT NULL) + (SELECT count(*) FROM content_blocks WHERE is_subagent \
     <> 0 OR is_copy <> 0 OR fts_state <> 0 OR doc_id IS NOT NULL)";
/// A session that has a project already: the second one.
const SESSION_WITH_PROJECT_SQL: &str = "INSERT INTO projects (cwd, display_name) VALUES \
     ('/other', 'other'), ('/work', 'work'); \
     INSERT INTO sessions (session_uuid, project_id) VALUES ('s-main', 2);";

/// The file of [`written_db`] and its id: the third.
const FILE: &str = "a.jsonl";
const FILE_ID: i64 = 3;
const SESSION: &str = "s-main";
/// Offset of the first line of [`LINES`], and its number.
const OFFSET: u64 = 1000;
const FIRST: u64 = 7;
/// Bytes of the string content of the fifth line of [`LINES`], which holds `{LONG}`
/// in their place, and the bytes stored of them.
const LONG_TEXT: usize = 70_000;
const STORED_LIMIT: usize = 64 * 1024;
/// A user line, an assistant line with three blocks, a line without a row, a user
/// line with four blocks, a user line with long text, an assistant line without
/// blocks and a title record.
const LINES: [&str; 7] = [
    r#"{"type":"user","uuid":"u-a","parentUuid":"p-a","isSidechain":true,"timestamp":"2026-01-02T16:00:01.250Z","origin":{"kind":"peer"},"message":{"content":"prompt text"}}"#,
    r#"{"type":"assistant","uuid":"u-b","parentUuid":"u-a","timestamp":"2025-06-30T23:59:59.999Z","requestId":"req-c","effort":"high","message":{"id":"msg-d","model":"model-e","stop_reason":"tool_use","usage":{"input_tokens":11,"output_tokens":22,"cache_creation_input_tokens":33,"cache_read_input_tokens":44},"content":[{"type":"thinking","thinking":"hidden"},{"type":"text","text":"answer"},{"type":"tool_use","id":"toolu-f","name":"Bash","input":{"command":"ls"}}]}}"#,
    r#"{"type":"system","subtype":"x"}"#,
    r#"{"type":"user","uuid":"u-g","isMeta":true,"timestamp":"2026-01-02T16:00:02Z","message":{"content":[{"type":"tool_result","tool_use_id":"toolu-f","content":"out","is_error":true},{"type":"tool_result","tool_use_id":"toolu-h","content":"fine"},{"type":"image","source":{"type":"base64","data":"aGk="}},{"type":"mystery"}]}}"#,
    r#"{"type":"user","isCompactSummary":true,"timestamp":"2026-01-02T16:00:03Z","message":{"content":"{LONG}"}}"#,
    r#"{"type":"assistant","uuid":"u-i","isSidechain":true,"message":{"id":"msg-j","model":"model-k","usage":{"output_tokens":5}}}"#,
    r#"{"type":"custom-title","customTitle":"My title"}"#,
];
/// A user line and an assistant line, for tests that need some rows.
const TWO_LINES: [&str; 2] = [
    r#"{"type":"user","uuid":"u-1","message":{"content":"hello"}}"#,
    r#"{"type":"assistant","uuid":"u-2","message":{"id":"m-1","model":"model-x","content":[{"type":"text","text":"hi"},{"type":"text","text":"there"}]}}"#,
];
const CANARY: &str = "canary-7f3e-secret-value";

/// A migrated database in memory that enforces foreign keys, without any row.
pub(super) fn empty_db() -> Connection {
    let mut conn = Connection::open_in_memory().expect("in-memory database");
    migrate(&mut conn).expect("migration");
    conn.pragma_update(None, "foreign_keys", true)
        .expect("foreign keys");
    let enforced: bool = conn
        .query_row("PRAGMA foreign_keys", [], |row| row.get(0))
        .expect("setting");
    assert!(enforced);
    conn
}

/// A migrated database in memory that enforces foreign keys, with one source and a
/// file row for each of `rel_paths`, numbered from 1.
pub(super) fn indexed_db(rel_paths: &[&str]) -> Connection {
    let conn = empty_db();
    conn.execute(ADD_SOURCE_SQL, []).expect("source");
    for rel_path in rel_paths {
        conn.execute(ADD_FILE_SQL, [rel_path]).expect("file");
    }
    conn
}

/// The text of `lines`, each ended by a line feed, with `{LONG}` replaced.
fn text_of(lines: &[&str]) -> String {
    let long = "y".repeat(LONG_TEXT);
    lines
        .iter()
        .map(|line| format!("{}\n", line.replace("{LONG}", &long)))
        .collect()
}

/// The rows of `lines`, read as one piece that starts at `offset` with line `first`.
fn rows_of(lines: &[&str], offset: u64, first: u64) -> Vec<LineRow> {
    let text = text_of(lines);
    let piece = Piece::Lines(Chunk {
        bytes: text.as_bytes(),
        offset,
        first_line: first,
    });
    let mut rows = Vec::new();
    map_into(&mut RowMapper::default(), &piece, &mut rows);
    rows
}

/// Adds the rows of `piece` to `rows`.
fn map_into(mapper: &mut RowMapper, piece: &Piece<'_>, rows: &mut Vec<LineRow>) {
    let Ok(()) = mapper.map_piece(piece, |row| {
        rows.push(row);
        Ok::<_, Infallible>(())
    });
}

/// Writes `rows` to the file row `file_id` of the session `uuid` in one transaction:
/// committed when every write succeeds, otherwise rolled back, as the caller of the
/// writer does, with the model ids forgotten.
fn write_rows(
    conn: &mut Connection,
    (file_id, uuid): (i64, &str),
    rows: Vec<LineRow>,
    models: &mut ModelIds,
) -> Result<LineCounts, Halt> {
    let tx = conn.transaction().expect("transaction");
    let mut writer = LineWriter::new(&tx, file_id, uuid).expect("writer");
    for row in rows {
        if let Err(halt) = writer.write(&tx, row, models) {
            drop(tx);
            models.forget();
            return Err(halt);
        }
    }
    writer.end_batch(&tx).expect("session written");
    tx.commit().expect("commit");
    Ok(writer.counts())
}

/// Writes `lines` from offset 0 to the file row `file_id` in a pass of its own.
fn write_lines(conn: &mut Connection, file_id: i64, lines: &[&str]) -> LineCounts {
    let rows = rows_of(lines, 0, FIRST_LINE);
    write_rows(conn, (file_id, SESSION), rows, &mut ModelIds::default()).expect("written")
}

/// A value as SQL would write it, text in single quotes.
fn render(value: &Value) -> String {
    match value {
        Value::Null => "NULL".to_owned(),
        Value::Integer(value) => value.to_string(),
        Value::Real(value) => format!("{value:?}"),
        Value::Text(text) => format!("'{text}'"),
        Value::Blob(_) => "BLOB".to_owned(),
    }
}

/// Every row that `sql` returns, its values rendered and joined by spaces.
pub(super) fn table(conn: &Connection, sql: &str) -> Vec<String> {
    let mut stmt = conn.prepare(sql).expect("query");
    let width = stmt.column_count();
    let rows = stmt
        .query_map([], |row| {
            (0..width)
                .map(|index| row.get::<_, Value>(index).map(|value| render(&value)))
                .collect::<Result<Vec<_>, _>>()
                .map(|values| values.join(" "))
        })
        .expect("rows");
    rows.collect::<Result<_, _>>().expect("values")
}

/// The rows of every table that the writer fills, ids replaced by what they lead to.
pub(super) fn dump(conn: &Connection) -> [Vec<String>; 8] {
    [
        table(conn, MESSAGE_ROWS_SQL),
        table(conn, BLOCK_ROWS_SQL),
        table(conn, SESSION_ROWS_SQL),
        table(conn, MODEL_ROWS_SQL),
        table(conn, PROJECT_ROWS_SQL),
        table(conn, SESSION_PROJECTS_SQL),
        table(conn, SESSION_TIMES_SQL),
        table(conn, SESSION_TITLES_SQL),
    ]
}

/// The progress columns of every file row.
pub(super) const FILE_ROWS_SQL: &str = "SELECT id, rel_path, kind, status, size, mtime_ns, \
     file_key, head_hash, indexed_offset, indexed_lines, anchor_hash, bad_lines, \
     last_indexed_at FROM files ORDER BY id";
/// Every parse error column but the version.
const PARSE_ERROR_PLACES_SQL: &str = "SELECT f.rel_path, e.byte_offset, e.category, e.line, \
     e.column, e.code FROM parse_errors e JOIN files f ON f.id = e.file_id \
     ORDER BY e.file_id, e.byte_offset";
/// The version of every parse error, by its offset.
pub(super) const VERSIONS_SQL: &str =
    "SELECT byte_offset, version FROM parse_errors ORDER BY byte_offset";

/// Every table that a write fills.
pub(super) fn full_dump(conn: &Connection) -> Vec<Vec<String>> {
    let mut tables = dump(conn).to_vec();
    tables.push(table(conn, FILE_ROWS_SQL));
    tables.push(table(conn, PARSE_ERROR_ROWS_SQL));
    tables
}

/// Every table that a write fills, but the versions of the parse errors.
pub(super) fn dump_but_versions(conn: &Connection) -> Vec<Vec<String>> {
    let mut tables = dump(conn).to_vec();
    tables.push(table(conn, FILE_ROWS_SQL));
    tables.push(table(conn, PARSE_ERROR_PLACES_SQL));
    tables
}

pub(super) fn count(conn: &Connection, table: &str) -> i64 {
    conn.query_row(&format!("SELECT count(*) FROM {table}"), [], |row| {
        row.get(0)
    })
    .expect("count")
}

/// A database whose third file holds the rows of [`LINES`], of a session that has a
/// project already, and the counts of the write.
fn written_db() -> (Connection, LineCounts) {
    let mut conn = indexed_db(&["x.jsonl", "y.jsonl", FILE]);
    conn.execute_batch(SESSION_WITH_PROJECT_SQL)
        .expect("session");
    let rows = rows_of(&LINES, OFFSET, FIRST);
    let mut models = ModelIds::default();
    let counts = write_rows(&mut conn, (FILE_ID, SESSION), rows, &mut models).expect("written");
    (conn, counts)
}

/// Number, offset, length and hash of each line of [`LINES`], rendered.
fn places() -> Vec<(String, u64)> {
    let text = text_of(&LINES);
    let mut offset = OFFSET;
    (FIRST..)
        .zip(text.split_terminator('\n'))
        .map(|(number, line)| {
            let start = offset;
            let len = u64::try_from(line.len()).expect("small");
            offset += len + 1;
            let hash = xxh3(line.as_bytes());
            (format!("{number} {start} {len} {hash}"), start)
        })
        .collect()
}

fn hash(text: &str) -> i64 {
    xxh3(text.as_bytes())
}

#[test]
fn message_rows_land_with_every_column() {
    let (conn, counts) = written_db();
    let places = places();
    let row = |line: usize, rest: &str| format!("'s-main' 'a.jsonl' {} {rest}", places[line].0);
    let none = "NULL NULL NULL NULL NULL NULL NULL NULL NULL";
    let expected = [
        row(
            0,
            &format!("'u-a' 'p-a' 'user' 'user' 'peer' 1 0 0 1767369601250 {none} 0"),
        ),
        row(
            1,
            "'u-b' 'u-a' 'assistant' 'assistant' NULL 0 0 0 1751327999999 'model-e' 'high' \
            'msg-d' 'req-c' 11 22 33 44 'tool_use' 1",
        ),
        row(
            3,
            &format!("'u-g' NULL 'user' 'user' NULL 0 1 0 1767369602000 {none} 0"),
        ),
        row(
            4,
            &format!("NULL NULL 'user' 'user' NULL 0 0 1 1767369603000 {none} 0"),
        ),
        row(
            5,
            "'u-i' NULL 'assistant' 'assistant' NULL 1 0 0 NULL 'model-k' NULL 'msg-j' \
            NULL NULL 5 NULL NULL NULL 0",
        ),
        row(
            6,
            &format!("NULL NULL 'custom-title' NULL NULL 0 0 0 NULL {none} 0"),
        ),
    ];
    assert_eq!(table(&conn, MESSAGE_ROWS_SQL), expected);
    let unbound: i64 = conn
        .query_row(UNBOUND_COLUMNS_SQL, [], |row| row.get(0))
        .expect("count");
    assert_eq!(unbound, 0);
    assert_eq!(table(&conn, MODEL_ROWS_SQL), ["1 'model-e'", "2 'model-k'"]);
    let session = ["1 's-main' '' 'a.jsonl' '/work'"];
    assert_eq!(table(&conn, SESSION_ROWS_SQL), session);
    let expected_counts = LineCounts {
        messages: 6,
        blocks: 10,
        bad_lines: 0,
        issues_kept: 0,
    };
    assert_eq!(counts, expected_counts);
}

#[test]
fn blocks_get_the_session_project_time_and_role_of_their_message() {
    let (conn, _) = written_db();
    let places = places();
    let block = |line: usize, rest: &str| format!("'a.jsonl' {} {rest}", places[line].1);
    let of = "'s-main' '/work'";
    let long = "y".repeat(STORED_LIMIT);
    let expected = [
        block(
            0,
            &format!(
                "0 'text' {of} 1767369601250 'user' NULL NULL NULL 'prompt text' \
            11 11 0 {}",
                hash("prompt text")
            ),
        ),
        block(
            1,
            &format!(
                "0 'thinking' {of} 1751327999999 'assistant' NULL NULL NULL NULL \
            NULL 0 0 NULL"
            ),
        ),
        block(
            1,
            &format!(
                "1 'text' {of} 1751327999999 'assistant' NULL NULL NULL 'answer' \
            6 6 0 {}",
                hash("answer")
            ),
        ),
        block(
            1,
            &format!(
                "2 'tool_use' {of} 1751327999999 'assistant' 'Bash' 'toolu-f' NULL \
            'command: ls' 11 11 0 {}",
                hash("command: ls")
            ),
        ),
        block(
            3,
            &format!(
                "0 'tool_result' {of} 1767369602000 'user' NULL 'toolu-f' 1 'out' \
            3 3 0 {}",
                hash("out")
            ),
        ),
        block(
            3,
            &format!(
                "1 'tool_result' {of} 1767369602000 'user' NULL 'toolu-h' 0 'fine' \
            4 4 0 {}",
                hash("fine")
            ),
        ),
        block(
            3,
            &format!(
                "2 'image' {of} 1767369602000 'user' NULL NULL NULL NULL NULL 0 0 \
            NULL"
            ),
        ),
        block(
            3,
            &format!(
                "3 'other' {of} 1767369602000 'user' NULL NULL NULL NULL NULL 0 0 \
            NULL"
            ),
        ),
        block(
            4,
            &format!(
                "0 'text' {of} 1767369603000 'user' NULL NULL NULL \
            'yyyyyyyyyyyyyyyy' 65536 70000 1 {}",
                hash(&long)
            ),
        ),
        block(
            6,
            &format!(
                "0 'title' {of} NULL NULL NULL NULL NULL 'My title' 8 8 0 {}",
                hash("My title")
            ),
        ),
    ];
    assert_eq!(table(&conn, BLOCK_ROWS_SQL), expected);
}

#[test]
fn every_record_and_block_kind_lands_in_the_schema() {
    let lines = [
        r#"{"type":"user","message":{"content":[{"type":"text","text":"a"},{"type":"tool_result"},{"type":"thinking"},{"type":"image"},{"type":"tool_use"},{"type":"redacted_thinking"},{"type":"document"},1,"s",null,[]]}}"#,
        r#"{"type":"assistant","uuid":" ","parentUuid":" ","requestId":" ","message":{"id":" ","model":" ","content":{"a":1}}}"#,
        r#"{"type":"assistant","uuid":"","requestId":"","message":{"id":"","model":"","content":7}}"#,
        r#"{"type":"user","message":{"content":null}}"#,
        r#"{"type":"ai-title","aiTitle":"generated"}"#,
        r#"{"type":"custom-title","customTitle":""}"#,
        r#"{"type":"agent-name","agentName":"helper"}"#,
        r#"{"type":"ai-title"}"#,
        r#"{"type":"last-prompt","lastPrompt":"p"}"#,
        r#"{"type":"no-such-type"}"#,
        "",
        "   ",
    ];
    let mut conn = indexed_db(&[FILE]);
    let counts = write_lines(&mut conn, 1, &lines);
    assert_eq!(counts.messages, 8);
    assert_eq!(count(&conn, "messages"), 8);
    let types = table(&conn, "SELECT DISTINCT type FROM messages ORDER BY type");
    let expected = [
        "'agent-name'",
        "'ai-title'",
        "'assistant'",
        "'custom-title'",
        "'user'",
    ];
    assert_eq!(types, expected);
    let kinds = table(
        &conn,
        "SELECT DISTINCT kind FROM content_blocks ORDER BY kind",
    );
    let expected = [
        "'image'",
        "'other'",
        "'text'",
        "'thinking'",
        "'title'",
        "'tool_result'",
        "'tool_use'",
    ];
    assert_eq!(kinds[..], expected[..]);
    assert_eq!(table(&conn, MODEL_ROWS_SQL), ["1 ' '"]);
    assert!(table(&conn, "PRAGMA foreign_key_check").is_empty());
    assert_eq!(table(&conn, "PRAGMA integrity_check"), ["'ok'"]);
}

#[test]
fn a_line_written_twice_adds_nothing() {
    let (mut conn, _) = written_db();
    let before = dump(&conn);
    let mut models = ModelIds::default();
    let nothing = LineCounts::default();
    for _ in 0..2 {
        // A new pass knows no model id; the same pass has them all.
        let rows = rows_of(&LINES, OFFSET, FIRST);
        let counts = write_rows(&mut conn, (FILE_ID, SESSION), rows, &mut models);
        assert_eq!(counts, Ok(nothing));
        assert_eq!(dump(&conn), before);
    }
}

#[test]
fn a_transcript_read_again_from_an_earlier_line_adds_only_the_lines_after() {
    let (whole, _) = written_db();
    let mut conn = indexed_db(&["x.jsonl", "y.jsonl", FILE]);
    conn.execute_batch(SESSION_WITH_PROJECT_SQL)
        .expect("session");
    let mut models = ModelIds::default();
    let (head, _) = LINES.split_at(4);
    let rows = rows_of(head, OFFSET, FIRST);
    write_rows(&mut conn, (FILE_ID, SESSION), rows, &mut models).expect("head");
    let rows = rows_of(&LINES, OFFSET, FIRST);
    let counts = write_rows(
        &mut conn,
        (FILE_ID, SESSION),
        rows,
        &mut ModelIds::default(),
    );
    let after = LineCounts {
        messages: 3,
        blocks: 2,
        bad_lines: 0,
        issues_kept: 0,
    };
    assert_eq!(counts, Ok(after));
    assert_eq!(dump(&conn), dump(&whole));
}

#[test]
fn a_block_already_in_its_place_is_kept() {
    let mut conn = indexed_db(&[FILE]);
    conn.pragma_update(None, "foreign_keys", false)
        .expect("foreign keys off");
    conn.execute(
        "INSERT INTO content_blocks (message_id, block_index, kind, session_id, text) \
         VALUES (2, 1, 'text', 1, 'kept')",
        [],
    )
    .expect("a block without its message");
    conn.pragma_update(None, "foreign_keys", true)
        .expect("foreign keys on");
    let counts = write_lines(&mut conn, 1, &TWO_LINES);
    assert_eq!((counts.messages, counts.blocks), (2, 2));
    let texts = table(
        &conn,
        "SELECT message_id, block_index, text FROM content_blocks ORDER BY id",
    );
    assert_eq!(texts, ["2 1 'kept'", "1 0 'hello'", "2 0 'hi'"]);
}

#[test]
fn model_names_share_one_row() {
    let lines = [
        r#"{"type":"assistant","message":{"model":"model-x"}}"#,
        r#"{"type":"assistant","message":{"model":"model-y"}}"#,
        r#"{"type":"assistant","message":{"model":"model-x"}}"#,
        r#"{"type":"assistant","message":{}}"#,
        r#"{"type":"user"}"#,
    ];
    let mut conn = indexed_db(&[FILE, "b.jsonl"]);
    write_lines(&mut conn, 1, &lines);
    let names = "SELECT d.raw_name FROM messages m LEFT JOIN models d ON d.id = m.model_id \
                 ORDER BY m.file_id, m.byte_offset";
    let expected = ["'model-x'", "'model-y'", "'model-x'", "NULL", "NULL"];
    assert_eq!(table(&conn, names), expected);
    assert_eq!(table(&conn, MODEL_ROWS_SQL), ["1 'model-x'", "2 'model-y'"]);
    // Another pass finds the rows of the names in the database.
    write_lines(&mut conn, 2, &lines[..2]);
    assert_eq!(table(&conn, MODEL_ROWS_SQL), ["1 'model-x'", "2 'model-y'"]);
    assert_eq!(table(&conn, names)[5..], ["'model-x'", "'model-y'"]);
}

/// The id of the model of the assistant line `line` of `lines`, written in its own
/// transaction with `models`.
fn model_of_line(conn: &mut Connection, models: &mut ModelIds, line: i64) -> Value {
    let lines = [r#"{"type":"assistant","message":{"model":"model-x"}}"#];
    let number = u64::try_from(line).expect("a line number");
    let rows = rows_of(&lines, number * 100, number);
    write_rows(conn, (1, SESSION), rows, models).expect("written");
    conn.query_row(
        "SELECT model_id FROM messages WHERE line_no = ?1",
        [line],
        |row| row.get(0),
    )
    .expect("model id")
}

#[test]
fn model_ids_are_kept_for_the_pass_until_forgotten() {
    let mut conn = indexed_db(&[FILE]);
    let mut models = ModelIds::default();
    assert_eq!(model_of_line(&mut conn, &mut models, 1), Value::Integer(1));
    // The name of the row changes behind the pass, which keeps using its id.
    conn.execute("UPDATE models SET raw_name = 'renamed'", [])
        .expect("renamed");
    assert_eq!(model_of_line(&mut conn, &mut models, 2), Value::Integer(1));
    assert_eq!(count(&conn, "models"), 1);
    models.forget();
    assert_eq!(model_of_line(&mut conn, &mut models, 3), Value::Integer(2));
    assert_eq!(table(&conn, MODEL_ROWS_SQL), ["1 'renamed'", "2 'model-x'"]);
}

#[test]
fn model_ids_are_forgotten_past_the_most_names_kept() {
    const KEPT: usize = 1024;
    let mut conn = indexed_db(&[FILE]);
    let tx = conn.transaction().expect("transaction");
    let mut models = ModelIds::default();
    let first = models.id(&tx, "m-0").expect("first");
    tx.execute("UPDATE models SET raw_name = 'renamed'", [])
        .expect("renamed");
    for name in 1..KEPT {
        models.id(&tx, &format!("m-{name}")).expect("an id");
    }
    assert_eq!(models.id(&tx, "m-0"), Ok(first), "all names are kept");
    models.id(&tx, &format!("m-{KEPT}")).expect("one more");
    let again = models.id(&tx, "m-0").expect("looked up again");
    assert_ne!(again, first, "the cache started again");
}

/// The assistant line of the model `model` at `offset`, line 1.
fn model_line(model: &str, offset: u64) -> Vec<LineRow> {
    let line = format!(r#"{{"type":"assistant","message":{{"model":"{model}"}}}}"#);
    rows_of(&[&line], offset, 1)
}

/// Writes the line of `model` in a transaction that rolls back, and leaves the model
/// ids of `models` as they are.
fn rolled_back_model(conn: &mut Connection, models: &mut ModelIds, model: &str) {
    let tx = conn.transaction().expect("transaction");
    let mut writer = LineWriter::new(&tx, 1, SESSION).expect("writer");
    for row in model_line(model, 0) {
        writer.write(&tx, row, models).expect("written");
    }
}

const MESSAGE_MODELS_SQL: &str = "SELECT m.byte_offset, d.raw_name FROM messages m \
     LEFT JOIN models d ON d.id = m.model_id ORDER BY m.byte_offset";

#[test]
fn model_ids_forgotten_after_a_rollback_name_the_right_rows() {
    let mut conn = indexed_db(&[FILE]);
    let mut models = ModelIds::default();
    rolled_back_model(&mut conn, &mut models, "model-x");
    models.forget();
    let mut rows = model_line("model-y", 0);
    rows.extend(model_line("model-x", 100));
    write_rows(&mut conn, (1, SESSION), rows, &mut models).expect("written");
    let expected = ["0 'model-y'", "100 'model-x'"];
    assert_eq!(table(&conn, MESSAGE_MODELS_SQL), expected);
    assert_eq!(table(&conn, MODEL_ROWS_SQL), ["1 'model-y'", "2 'model-x'"]);
}

/// Breaks the contract on purpose, to show what it guards against: the ids are kept
/// past a rollback. An id that names no row fails the next write; once another name
/// takes the freed id, the kept name is stored with the wrong model, without an error.
#[test]
fn model_ids_kept_past_a_rollback_break_the_contract() {
    let mut conn = indexed_db(&[FILE]);
    let mut models = ModelIds::default();
    rolled_back_model(&mut conn, &mut models, "model-x");
    let tx = conn.transaction().expect("transaction");
    let mut writer = LineWriter::new(&tx, 1, SESSION).expect("writer");
    for row in model_line("model-x", 0) {
        let Err(Halt::Database(_)) = writer.write(&tx, row, &mut models) else {
            panic!("the id names no row");
        };
    }
    drop(tx);
    let tx = conn.transaction().expect("transaction");
    let mut writer = LineWriter::new(&tx, 1, SESSION).expect("writer");
    let mut rows = model_line("model-y", 0);
    rows.extend(model_line("model-x", 100));
    for row in rows {
        writer.write(&tx, row, &mut models).expect("no error");
    }
    tx.commit().expect("commit");
    let wrong = ["0 'model-y'", "100 'model-y'"];
    assert_eq!(table(&conn, MESSAGE_MODELS_SQL), wrong);
}

/// Bytes of the longest model name whose id a pass keeps.
const LONGEST_KEPT_NAME: usize = 256;

/// Whether the id of the model `name` is kept: the row of the name is renamed behind
/// the pass, which then adds a row only when it looks the name up.
fn name_is_kept(name: &str) -> bool {
    let mut conn = indexed_db(&[FILE]);
    let tx = conn.transaction().expect("transaction");
    let mut models = ModelIds::default();
    let first = models.id(&tx, name).expect("added");
    tx.execute("UPDATE models SET raw_name = 'renamed'", [])
        .expect("renamed");
    let second = models.id(&tx, name).expect("an id");
    assert_eq!(models.id(&tx, name), Ok(second), "the same id once more");
    second == first
}

#[test]
fn model_names_past_the_longest_kept_are_looked_up_each_time() {
    let lens = [
        1,
        LONGEST_KEPT_NAME,
        LONGEST_KEPT_NAME + 1,
        4 * LONGEST_KEPT_NAME,
    ];
    let kept = lens.map(|len| name_is_kept(&"m".repeat(len)));
    assert_eq!(kept, [true, true, false, false]);
}

#[test]
fn the_longest_kept_model_name_is_counted_in_bytes() {
    let wide = "€";
    // The fewest characters of three bytes each that are past the longest name kept
    // when counted in bytes; counted in characters, they are not.
    let past = LONGEST_KEPT_NAME / wide.len() + 1;
    assert!(wide.repeat(past).len() > LONGEST_KEPT_NAME && past <= LONGEST_KEPT_NAME);
    assert!(!name_is_kept(&wide.repeat(past)), "too many bytes");
    assert!(name_is_kept(&wide.repeat(past - 1)), "few enough bytes");
}

#[test]
fn a_long_model_name_has_one_row() {
    let name = "m".repeat(LONGEST_KEPT_NAME + 1);
    let mut conn = indexed_db(&[FILE]);
    let mut rows = model_line(&name, 0);
    rows.extend(model_line(&name, 1000));
    write_rows(&mut conn, (1, SESSION), rows, &mut ModelIds::default()).expect("written");
    assert_eq!(table(&conn, MODEL_ROWS_SQL), [format!("1 '{name}'")]);
    assert_eq!(table(&conn, "SELECT model_id FROM messages"), ["1", "1"]);
}

#[test]
fn model_names_differ_in_letter_case() {
    let mut conn = indexed_db(&[FILE, "b.jsonl"]);
    let mut rows = model_line("Model-X", 0);
    rows.extend(model_line("model-x", 100));
    write_rows(&mut conn, (1, SESSION), rows, &mut ModelIds::default()).expect("written");
    // Another pass looks the lower-case name up in the database.
    let rows = model_line("model-x", 0);
    write_rows(&mut conn, (2, SESSION), rows, &mut ModelIds::default()).expect("written");
    assert_eq!(table(&conn, MODEL_ROWS_SQL), ["1 'Model-X'", "2 'model-x'"]);
    let expected = ["0 'Model-X'", "0 'model-x'", "100 'model-x'"];
    let names = "SELECT m.byte_offset, d.raw_name FROM messages m JOIN models d \
                 ON d.id = m.model_id ORDER BY m.byte_offset, m.file_id";
    assert_eq!(table(&conn, names), expected);
}

#[test]
fn a_line_in_a_stored_place_adds_no_blocks_even_when_it_differs() {
    let mut conn = indexed_db(&[FILE]);
    write_lines(
        &mut conn,
        1,
        &[r#"{"type":"user","message":{"content":"first"}}"#],
    );
    let other = [
        r#"{"type":"user","message":{"content":[{"type":"text","text":"a"},{"type":"text","text":"b"},{"type":"text","text":"c"}]}}"#,
    ];
    let counts = write_lines(&mut conn, 1, &other);
    assert_eq!((counts.messages, counts.blocks), (0, 0));
    let blocks = table(
        &conn,
        "SELECT message_id, block_index, text FROM content_blocks",
    );
    assert_eq!(blocks, ["1 0 'first'"]);
}

#[test]
fn one_session_row_per_session_id() {
    let mut conn = indexed_db(&[FILE, "copy.jsonl", "other.jsonl"]);
    write_lines(&mut conn, 1, &TWO_LINES);
    write_lines(&mut conn, 2, &TWO_LINES);
    assert_eq!(
        table(&conn, SESSION_ROWS_SQL),
        ["1 's-main' '' 'a.jsonl' NULL"]
    );
    let rows = "SELECT f.rel_path, m.uuid, s.session_uuid FROM messages m \
                JOIN files f ON f.id = m.file_id JOIN sessions s ON s.id = m.session_id \
                ORDER BY m.id";
    let expected = [
        "'a.jsonl' 'u-1' 's-main'",
        "'a.jsonl' 'u-2' 's-main'",
        "'copy.jsonl' 'u-1' 's-main'",
        "'copy.jsonl' 'u-2' 's-main'",
    ];
    assert_eq!(table(&conn, rows), expected);
    let other = rows_of(&TWO_LINES, 0, FIRST_LINE);
    write_rows(&mut conn, (3, "s-other"), other, &mut ModelIds::default()).expect("written");
    assert_eq!(count(&conn, "sessions"), 2);
}

#[test]
fn a_writer_writes_its_session_row_once() {
    let mut conn = indexed_db(&[FILE, "copy.jsonl"]);
    for file_id in [1, 2] {
        let before = conn.total_changes();
        write_lines(&mut conn, file_id, &TWO_LINES);
        // The session row, two messages, three blocks and, in the first file, a model.
        let model = u64::from(file_id == 1);
        assert_eq!(conn.total_changes() - before, 6 + model);
    }
}

#[test]
fn a_session_whose_file_is_gone_goes_to_the_next_file() {
    let mut conn = indexed_db(&[FILE, "copy.jsonl"]);
    write_lines(&mut conn, 1, &TWO_LINES);
    conn.execute("DELETE FROM files WHERE id = 1", [])
        .expect("file gone");
    assert_eq!(table(&conn, SESSION_ROWS_SQL), ["1 's-main' '' NULL NULL"]);
    write_lines(&mut conn, 2, &TWO_LINES);
    assert_eq!(
        table(&conn, SESSION_ROWS_SQL),
        ["1 's-main' '' 'copy.jsonl' NULL"]
    );
}

#[test]
fn lines_without_a_message_open_no_session() {
    let mut conn = indexed_db(&[FILE]);
    let lines = [
        r#"{"type":"system","uuid":"u-1","sessionId":"s-other"}"#,
        r#"{"type":"attachment","uuid":"u-2","cwd":"/home/user/other"}"#,
        r#"{"type":"continued-in","sessionId":"s-other","continuedInSessionId":"s-next"}"#,
        r#"{"type":"fork-context-ref","agentId":"a-1","parentSessionId":"s-other"}"#,
        r#"{"type":"cost-state","sessionId":"s-other","modelUsage":{"m":{"inputTokens":1}}}"#,
        "not json",
        r#"{"type":"last-prompt"}"#,
    ];
    let counts = write_lines(&mut conn, 1, &lines);
    assert_eq!((counts.messages, counts.bad_lines), (0, 1));
    assert_eq!(count(&conn, "sessions"), 0);
    // A title record alone opens one.
    write_lines(&mut conn, 1, &[r#"{"type":"ai-title","aiTitle":"t"}"#]);
    assert_eq!(count(&conn, "sessions"), 1);
}

#[test]
fn positions_past_the_integer_range_are_refused() {
    const PAST: u64 = 1 << 63;
    assert_eq!(int(PAST - 1), Ok(i64::MAX));
    assert_eq!(int(PAST), Err(Halt::OutOfRange));
    assert_eq!(int(u64::MAX), Err(Halt::OutOfRange));
    let mut conn = indexed_db(&[FILE]);
    let tx = conn.transaction().expect("transaction");
    let mut models = ModelIds::default();
    let set: [fn(&mut LineRow); 3] = [
        |row| message_mut(row).position.line_no = PAST,
        |row| message_mut(row).position.byte_offset = PAST,
        |row| message_mut(row).position.byte_len = PAST,
    ];
    for set in set {
        let mut rows = rows_of(&TWO_LINES[1..], 0, FIRST_LINE);
        set(&mut rows[0]);
        let mut writer = LineWriter::new(&tx, 1, SESSION).expect("writer");
        let row = rows.pop().expect("a row");
        assert_eq!(writer.write(&tx, row, &mut models), Err(Halt::OutOfRange));
        for table in ["sessions", "models", "messages", "content_blocks"] {
            assert_eq!(count(&tx, table), 0, "the line wrote nothing");
        }
    }
    let mut writer = LineWriter::new(&tx, 1, SESSION).expect("writer");
    for row in rows_of(&TWO_LINES[1..], PAST - 1, FIRST_LINE) {
        writer
            .write(&tx, row, &mut models)
            .expect("the last offset fits");
    }
    assert_eq!(count(&tx, "messages"), 1);
}

fn message_mut(row: &mut LineRow) -> &mut MessageRow {
    match row {
        LineRow::Message(message) => message,
        LineRow::Issue(_) => panic!("an issue row"),
    }
}

/// A temporary trigger that refuses the second block of a message with a message
/// that holds the canary.
const REFUSE_SECOND_BLOCK_SQL: &str = "CREATE TEMP TRIGGER refuse BEFORE INSERT ON \
     main.content_blocks WHEN NEW.block_index = 1 \
     BEGIN SELECT RAISE(ABORT, 'canary-7f3e-secret-value'); END";

#[test]
fn a_failed_write_leaves_the_transaction_to_the_caller() {
    let mut conn = indexed_db(&[FILE]);
    conn.execute_batch(REFUSE_SECOND_BLOCK_SQL)
        .expect("trigger");
    let mut models = ModelIds::default();
    let tx = conn.transaction().expect("transaction");
    let mut writer = LineWriter::new(&tx, 1, SESSION).expect("writer");
    let mut rows = rows_of(&TWO_LINES, 0, FIRST_LINE).into_iter();
    let first = rows.next().expect("user row");
    writer.write(&tx, first, &mut models).expect("written");
    let second = rows.next().expect("assistant row");
    let Err(Halt::Database(_)) = writer.write(&tx, second, &mut models) else {
        panic!("the trigger refuses the second block");
    };
    // A refused row leaves the rows written before it in the open transaction.
    assert!(!tx.is_autocommit());
    let held = ["sessions", "models", "messages", "content_blocks"].map(|table| count(&tx, table));
    assert_eq!(held, [1, 1, 2, 2]);
    drop(tx);
    let left =
        ["sessions", "models", "messages", "content_blocks"].map(|table| count(&conn, table));
    assert_eq!(left, [0; 4]);
}

/// Every table that the writer fills.
const WRITTEN_TABLES: [&str; 5] = [
    "sessions",
    "models",
    "messages",
    "content_blocks",
    "parse_errors",
];
/// Pages that the database may grow by, past its size with the schema, before its
/// disk counts as full.
const SPARE_PAGES: i64 = 4;
/// Bytes of the long text of each line that fills the disk: as many as a block keeps,
/// so that the row holding it takes more pages than [`SPARE_PAGES`].
const FILL_TEXT: usize = STORED_LIMIT;
/// Lines that fill the disk, at most; a test that writes them all fails.
const MAX_FILL_LINES: u64 = 100;

/// A user line whose one block holds the long text. Its message row is short and
/// seldom needs a new page, so the disk fills while its block is inserted.
fn block_fill_line() -> String {
    let text = "z".repeat(FILL_TEXT);
    format!(r#"{{"type":"user","message":{{"content":"{text}"}}}}"#)
}

/// An assistant line without blocks whose request id is the long text, so the disk
/// fills while its message row is inserted.
fn message_fill_line() -> String {
    let id = "z".repeat(FILL_TEXT);
    format!(r#"{{"type":"assistant","requestId":"{id}","message":{{"id":"m"}}}}"#)
}

/// On a full disk SQLite takes back only the failed statement when the statement
/// keeps a journal of its own, as an insert that returns the id of its row does: the
/// message insert. Otherwise it rolls the whole transaction back, as on the block
/// insert. The disk here fills while a block is inserted: the message row of the last
/// line is added, its block is not.
fn full_at_a_block(
    conn: &mut Connection,
) -> (rusqlite::Transaction<'_>, LineWriter<'static>, Halt) {
    let (tx, writer, halt, fitted) = filled_disk(conn, &block_fill_line());
    let counts = writer.counts();
    let found = (counts.messages, counts.blocks);
    assert_eq!(found, (fitted + 2, fitted + 2), "a block met the full disk");
    (tx, writer, halt)
}

/// As [`full_at_a_block`], but the disk fills while a message row is inserted, and no
/// block row of the lines that fill it is written.
fn full_at_a_message(
    conn: &mut Connection,
) -> (rusqlite::Transaction<'_>, LineWriter<'static>, Halt) {
    let (tx, writer, halt, fitted) = filled_disk(conn, &message_fill_line());
    let counts = writer.counts();
    let found = (counts.messages, counts.blocks);
    assert_eq!(found, (fitted + 1, 2), "a message row met the full disk");
    (tx, writer, halt)
}

/// Lets the database of `conn` grow by [`SPARE_PAGES`] pages only, then writes in a
/// new transaction an assistant line with a model, a bad line and copies of `line`
/// until the disk is full. Returns the transaction, its writer, the error and how
/// many copies were written before it.
fn filled_disk<'c>(
    conn: &'c mut Connection,
    line: &str,
) -> (rusqlite::Transaction<'c>, LineWriter<'static>, Halt, u64) {
    let pages: i64 = conn
        .query_row("PRAGMA page_count", [], |row| row.get(0))
        .expect("page count");
    let most: i64 = conn
        .pragma_update_and_check(None, "max_page_count", pages + SPARE_PAGES, |row| {
            row.get(0)
        })
        .expect("page limit");
    assert_eq!(most, pages + SPARE_PAGES);
    let tx = conn.transaction().expect("transaction");
    let mut writer = LineWriter::new(&tx, 1, SESSION).expect("writer");
    let mut models = ModelIds::default();
    let start = [TWO_LINES[1], "bad"];
    for row in rows_of(&start, 0, FIRST_LINE) {
        writer.write(&tx, row, &mut models).expect("fits");
    }
    let held = WRITTEN_TABLES.map(|table| count(&tx, table));
    assert_eq!(held, [1, 1, 1, 2, 1], "every table holds a row");
    let mut offset = u64::try_from(text_of(&start).len()).expect("small");
    let len = u64::try_from(line.len()).expect("small") + 1;
    for written in 0..MAX_FILL_LINES {
        for row in rows_of(&[line], offset, FIRST_LINE + 2 + written) {
            if let Err(halt) = writer.write(&tx, row, &mut models) {
                return (tx, writer, halt, written);
            }
        }
        offset += len;
    }
    panic!("the disk did not fill within {MAX_FILL_LINES} lines");
}

#[test]
fn a_full_disk_stops_the_write_with_a_database_error() {
    let fills: [fn(&mut Connection) -> Halt; 2] = [
        |conn| full_at_a_block(conn).2,
        |conn| full_at_a_message(conn).2,
    ];
    for fill in fills {
        let mut conn = indexed_db(&[FILE]);
        let halt = fill(&mut conn);
        let Halt::Database(super::WriteError::Database(failure)) = halt else {
            panic!("a database error, not {halt:?}");
        };
        assert_eq!(failure.code, Some(rusqlite::ErrorCode::DiskFull));
    }
}

#[test]
fn a_full_disk_met_by_a_block_ends_the_transaction_with_every_row_taken_back() {
    let mut conn = indexed_db(&[FILE]);
    let (tx, _, _) = full_at_a_block(&mut conn);
    assert!(tx.is_autocommit(), "SQLite ended the transaction");
    drop(tx);
    assert_eq!(WRITTEN_TABLES.map(|table| count(&conn, table)), [0; 5]);
}

#[test]
fn a_full_disk_met_by_a_message_row_takes_back_that_row_only() {
    let mut conn = indexed_db(&[FILE]);
    let (tx, writer, _) = full_at_a_message(&mut conn);
    assert!(!tx.is_autocommit(), "the transaction is still open");
    let messages = i64::try_from(writer.counts().messages).expect("few");
    let held = WRITTEN_TABLES.map(|table| count(&tx, table));
    assert_eq!(held, [1, 1, messages, 2, 1], "the rows written before stay");
    drop(tx);
    assert_eq!(WRITTEN_TABLES.map(|table| count(&conn, table)), [0; 5]);
}

/// Breaks the contract on purpose, to show why nothing more is written through a
/// transaction after a database error: once SQLite has ended it, a line written
/// through it is committed on its own, and stays when the transaction is dropped.
#[test]
fn writing_on_after_a_full_disk_breaks_the_contract() {
    let mut conn = indexed_db(&[FILE]);
    let (tx, mut writer, _) = full_at_a_block(&mut conn);
    for row in bad_lines(1, 0) {
        writer
            .write(&tx, row, &mut ModelIds::default())
            .expect("no error");
    }
    drop(tx);
    assert_eq!(count(&conn, "parse_errors"), 1);
}

#[test]
fn a_rollback_fails_once_a_full_disk_met_by_a_block_ended_the_transaction() {
    let mut conn = indexed_db(&[FILE]);
    let (tx, _, _) = full_at_a_block(&mut conn);
    assert!(
        tx.rollback().is_err(),
        "no transaction is left to roll back"
    );
}

#[test]
fn a_rollback_succeeds_after_a_full_disk_met_by_a_message_row() {
    let mut conn = indexed_db(&[FILE]);
    let (tx, _, _) = full_at_a_message(&mut conn);
    tx.rollback().expect("the transaction is still open");
}

#[test]
fn write_errors_keep_no_message() {
    let mut conn = indexed_db(&[FILE]);
    conn.execute_batch(REFUSE_SECOND_BLOCK_SQL)
        .expect("trigger");
    let raw = conn
        .execute(
            "INSERT INTO content_blocks (message_id, block_index, kind, session_id) \
             VALUES (1, 1, 'text', 1)",
            [],
        )
        .expect_err("refused");
    assert!(
        raw.to_string().contains(CANARY),
        "SQLite quotes the message"
    );
    let refused = write_rows(
        &mut conn,
        (1, SESSION),
        rows_of(&TWO_LINES, 0, 1),
        &mut ModelIds::default(),
    );
    let missing_file = write_rows(
        &mut conn,
        (9, CANARY),
        rows_of(&TWO_LINES, 0, 1),
        &mut ModelIds::default(),
    );
    for halt in [refused, missing_file] {
        let Err(Halt::Database(error)) = halt else {
            panic!("a database error");
        };
        let outputs = [format!("{halt:?}"), format!("{error:?}"), error.to_string()];
        for output in outputs {
            for quoted in [
                CANARY,
                "FOREIGN KEY",
                "constraint failed",
                "INSERT",
                "sessions",
            ] {
                assert!(!output.contains(quoted), "{output}");
            }
        }
        assert!(
            error
                .to_string()
                .starts_with("the index could not be written: database error")
        );
    }
}

pub(super) const PARSE_ERROR_ROWS_SQL: &str = "SELECT f.rel_path, e.byte_offset, e.category, e.line, \
     e.column, e.code, e.version FROM parse_errors e JOIN files f ON f.id = e.file_id \
     ORDER BY e.file_id, e.byte_offset";

/// `count` lines that are not JSON, from offset 0 or after `lines` lines of 4 bytes.
fn bad_lines(count: usize, after: u64) -> Vec<LineRow> {
    rows_of(&vec!["bad"; count], after * 4, after + 1)
}

#[test]
fn parse_error_rows_land_with_every_column() {
    let mut conn = indexed_db(&["x.jsonl", FILE]);
    let lines = [
        "oops",
        r#"{"type":"user","version":"2.1.300"}"#,
        r#"{"type":"user""#,
        r#"{"x":1}"#,
    ];
    let mut rows = rows_of(&lines, 40, 3);
    map_into(
        &mut RowMapper::default(),
        &Piece::Oversized {
            offset: 900,
            line: 20,
        },
        &mut rows,
    );
    let counts = write_rows(&mut conn, (2, SESSION), rows, &mut ModelIds::default());
    assert_eq!(
        counts.map(|counts| (counts.bad_lines, counts.issues_kept)),
        Ok((4, 4))
    );
    let expected = [
        "'a.jsonl' 40 'syntax' 3 1 'invalid_json' NULL",
        "'a.jsonl' 81 'eof' 5 14 'truncated_line' '2.1.300'",
        "'a.jsonl' 96 'data' 6 7 'unexpected_value' '2.1.300'",
        "'a.jsonl' 900 'io' 20 0 'read_failed' NULL",
    ];
    assert_eq!(table(&conn, PARSE_ERROR_ROWS_SQL), expected);
}

#[test]
fn an_unstorable_version_leaves_the_parse_error_without_one() {
    let mut conn = indexed_db(&[FILE]);
    let lines = [
        r#"{"type":"user","version":"2.1.300"}"#,
        r#"{"type":"assistant","version":"2.1 beta"}"#,
        "bad",
    ];
    write_lines(&mut conn, 1, &lines);
    assert_eq!(
        table(&conn, PARSE_ERROR_ROWS_SQL),
        ["'a.jsonl' 78 'syntax' 3 1 'invalid_json' NULL"]
    );
}

#[test]
fn parse_errors_stop_at_one_hundred_but_bad_lines_count_all() {
    for (lines, kept) in [(99, 99), (100, 100), (101, 100)] {
        let mut conn = indexed_db(&[FILE]);
        let counts = write_rows(
            &mut conn,
            (1, SESSION),
            bad_lines(lines, 0),
            &mut ModelIds::default(),
        )
        .expect("written");
        let lines = u64::try_from(lines).expect("small");
        assert_eq!((counts.bad_lines, counts.issues_kept), (lines, kept));
        assert_eq!(
            count(&conn, "parse_errors"),
            i64::try_from(kept).expect("small")
        );
        let last = "SELECT max(line) FROM parse_errors";
        assert_eq!(
            table(&conn, last),
            [kept.to_string()],
            "the first lines are kept"
        );
    }
}

#[test]
fn the_parse_error_limit_holds_for_each_file_across_passes() {
    let mut conn = indexed_db(&[FILE, "b.jsonl"]);
    let mut models = ModelIds::default();
    let first = write_rows(&mut conn, (1, SESSION), bad_lines(60, 0), &mut models);
    assert_eq!(first.map(|counts| counts.issues_kept), Ok(60));
    let second = write_rows(&mut conn, (1, SESSION), bad_lines(60, 60), &mut models);
    assert_eq!(
        second.map(|counts| (counts.bad_lines, counts.issues_kept)),
        Ok((60, 40))
    );
    let other = write_rows(&mut conn, (2, SESSION), bad_lines(30, 0), &mut models);
    assert_eq!(other.map(|counts| counts.issues_kept), Ok(30));
    let per_file = "SELECT file_id, count(*) FROM parse_errors GROUP BY file_id ORDER BY file_id";
    assert_eq!(table(&conn, per_file), ["1 100", "2 30"]);
}

#[test]
fn a_parse_error_written_twice_adds_nothing() {
    let mut conn = indexed_db(&[FILE]);
    let lines = [r#"{"type":"user","version":"1.0"}"#, "bad", "worse"];
    write_lines(&mut conn, 1, &lines);
    let before = table(&conn, PARSE_ERROR_ROWS_SQL);
    assert_eq!(before.len(), 2);
    let again = write_lines(&mut conn, 1, &lines);
    assert_eq!(
        (again.bad_lines, again.issues_kept, again.messages),
        (2, 0, 0)
    );
    assert_eq!(table(&conn, PARSE_ERROR_ROWS_SQL), before);
}

#[test]
fn stored_rows_hold_no_line_text() {
    let mut conn = indexed_db(&[FILE]);
    let lines = [
        r#"{"type":"user","version":"2.0"}"#,
        CANARY,
        &format!(r#"{{"type":"user","uuid":5,"x":"{CANARY}"}}"#),
        &format!(r#"{{"note":"{CANARY}""#),
    ];
    let counts = write_lines(&mut conn, 1, &lines);
    assert_eq!((counts.messages, counts.issues_kept), (2, 2));
    let texts = "SELECT count(*) FROM parse_errors WHERE instr(category || code || \
                 coalesce(version, ''), 'canary') > 0";
    assert_eq!(table(&conn, texts), ["0"]);
    for table_name in ["sessions", "messages", "content_blocks", "models"] {
        let rows = table(&conn, &format!("SELECT * FROM {table_name}"));
        assert!(rows.iter().all(|row| !row.contains(CANARY)), "{table_name}");
    }
}

#[test]
fn parse_error_positions_past_the_integer_range_are_refused() {
    const PAST: u64 = 1 << 63;
    let issue = |byte_offset, line, column| {
        LineRow::Issue(IssueRow {
            byte_offset,
            issue: ParseIssue {
                category: IssueCategory::Syntax,
                line,
                column,
                code: IssueCode::InvalidJson,
            },
            version: None,
        })
    };
    let mut conn = indexed_db(&[FILE]);
    let tx = conn.transaction().expect("transaction");
    let mut writer = LineWriter::new(&tx, 1, SESSION).expect("writer");
    let mut models = ModelIds::default();
    for row in [issue(PAST, 1, 1), issue(0, PAST, 1), issue(0, 1, PAST)] {
        assert_eq!(writer.write(&tx, row, &mut models), Err(Halt::OutOfRange));
    }
    assert_eq!(writer.counts(), LineCounts::default());
    assert_eq!(count(&tx, "parse_errors"), 0);
    let last = PAST - 1;
    writer
        .write(&tx, issue(last, last, last), &mut models)
        .expect("the largest fit");
    let stored = "SELECT byte_offset, line, column FROM parse_errors";
    assert_eq!(
        table(&tx, stored),
        [format!("{} {} {}", i64::MAX, i64::MAX, i64::MAX)]
    );
}

#[test]
fn a_parse_error_stored_already_does_not_count_toward_the_limit_again() {
    let mut conn = indexed_db(&[FILE]);
    write_rows(
        &mut conn,
        (1, SESSION),
        bad_lines(60, 0),
        &mut ModelIds::default(),
    )
    .expect("written");
    // The file read again from its start, with 50 more bad lines after the 60.
    let mut rows = bad_lines(60, 0);
    rows.extend(bad_lines(50, 60));
    let counts = write_rows(&mut conn, (1, SESSION), rows, &mut ModelIds::default());
    assert_eq!(
        counts.map(|counts| (counts.bad_lines, counts.issues_kept)),
        Ok((110, 40))
    );
    assert_eq!(count(&conn, "parse_errors"), 100);
}

#[test]
fn read_failures_count_toward_the_parse_error_limit() {
    let mut conn = indexed_db(&[FILE]);
    let mut mapper = RowMapper::default();
    let mut rows = Vec::new();
    for line in 1..=60 {
        map_into(
            &mut mapper,
            &Piece::Oversized {
                offset: line * 1000,
                line,
            },
            &mut rows,
        );
    }
    write_rows(&mut conn, (1, SESSION), rows, &mut ModelIds::default()).expect("written");
    let counts = write_rows(
        &mut conn,
        (1, SESSION),
        bad_lines(50, 0),
        &mut ModelIds::default(),
    );
    assert_eq!(counts.map(|counts| counts.issues_kept), Ok(40));
    let kept = "SELECT category, count(*) FROM parse_errors GROUP BY category ORDER BY category";
    assert_eq!(table(&conn, kept), ["'io' 60", "'syntax' 40"]);
}

const PROJECT_ROWS_SQL: &str = "SELECT id, cwd, slug, display_name FROM projects ORDER BY id";
/// The project and the working directory of each session.
const SESSION_PROJECTS_SQL: &str = "SELECT s.session_uuid, p.cwd, s.cwd FROM sessions s \
     LEFT JOIN projects p ON p.id = s.project_id ORDER BY s.id";
/// The project of each block, by the file and line of its message.
const BLOCK_PROJECTS_SQL: &str = "SELECT f.rel_path, m.line_no, b.block_index, p.cwd \
     FROM content_blocks b JOIN messages m ON m.id = b.message_id \
     JOIN files f ON f.id = m.file_id LEFT JOIN projects p ON p.id = b.project_id \
     ORDER BY m.file_id, m.byte_offset, b.block_index";

/// A `kind` line, `user` or `assistant`, with one text block, and with the working
/// directory `cwd` and the time `ts` when they are given.
fn message_line(kind: &str, cwd: Option<&str>, ts: Option<&str>) -> String {
    let mut line = json!({"type": kind, "message": {"content": [{"type": "text", "text": "t"}]}});
    if let Some(cwd) = cwd {
        line["cwd"] = json!(cwd);
    }
    if let Some(ts) = ts {
        line["timestamp"] = json!(ts);
    }
    line.to_string()
}

/// A user line without a working directory or a time.
fn plain_line() -> String {
    message_line("user", None, None)
}

/// A user line in the working directory `cwd`.
fn cwd_line(cwd: &str) -> String {
    message_line("user", Some(cwd), None)
}

fn refs(lines: &[String]) -> Vec<&str> {
    lines.iter().map(String::as_str).collect()
}

/// Writes `batches` to the file row `file_id` of the session `uuid`, one after the
/// other from offset 0, each in a transaction of its own, with one writer, as a pass
/// writes a transcript; returns what the writer added.
fn write_batches(
    conn: &mut Connection,
    (file_id, uuid): (i64, &str),
    batches: &[&[&str]],
) -> LineCounts {
    let mut models = ModelIds::default();
    let mut writer = None;
    let (mut offset, mut first) = (0, FIRST_LINE);
    for lines in batches {
        let tx = conn.transaction().expect("transaction");
        let writer =
            writer.get_or_insert_with(|| LineWriter::new(&tx, file_id, uuid).expect("writer"));
        for row in rows_of(lines, offset, first) {
            writer.write(&tx, row, &mut models).expect("written");
        }
        writer.end_batch(&tx).expect("session written");
        tx.commit().expect("commit");
        offset += u64::try_from(text_of(lines).len()).expect("small");
        first += u64::try_from(lines.len()).expect("small");
    }
    writer.map_or_else(LineCounts::default, |writer| writer.counts())
}

#[test]
fn project_is_the_first_working_directory_in_file_order() {
    let lines = [
        plain_line(),
        r#"{"type":"custom-title","customTitle":"t","cwd":"/title"}"#.to_owned(),
        message_line("assistant", None, None),
        message_line("assistant", Some("/a/b-c"), None),
        cwd_line("/x"),
        cwd_line("/a/b-c"),
        plain_line(),
    ];
    let mut conn = indexed_db(&[FILE]);
    let counts = write_batches(&mut conn, (1, SESSION), &[&refs(&lines)]);
    assert_eq!(counts.messages, 7);
    let session = ["'s-main' '/a/b-c' '/a/b-c'"];
    assert_eq!(table(&conn, SESSION_PROJECTS_SQL), session);
    assert_eq!(table(&conn, PROJECT_ROWS_SQL), ["1 '/a/b-c' NULL 'b-c'"]);
    let blocks: Vec<_> = (1..=7)
        .map(|line| format!("'a.jsonl' {line} 0 '/a/b-c'"))
        .collect();
    assert_eq!(table(&conn, BLOCK_PROJECTS_SQL), blocks);
    let before = dump(&conn);
    let again = write_batches(&mut conn, (1, SESSION), &[&refs(&lines)]);
    assert_eq!(again, LineCounts::default());
    assert_eq!(dump(&conn), before);
}

#[test]
fn a_later_pass_keeps_the_project() {
    let mut conn = indexed_db(&[FILE, "copy.jsonl"]);
    let head = [plain_line(), cwd_line("/a")];
    write_batches(&mut conn, (1, SESSION), &[&refs(&head)]);
    // The file read again from its start, with lines in other directories after.
    let whole = [plain_line(), cwd_line("/a"), cwd_line("/b"), plain_line()];
    let counts = write_batches(&mut conn, (1, SESSION), &[&refs(&whole)]);
    assert_eq!(counts.messages, 2);
    write_batches(&mut conn, (2, SESSION), &[&refs(&[cwd_line("/c")])]);
    assert_eq!(table(&conn, SESSION_PROJECTS_SQL), ["'s-main' '/a' '/a'"]);
    assert_eq!(table(&conn, PROJECT_ROWS_SQL), ["1 '/a' NULL 'a'"]);
    let blocks = [
        "'a.jsonl' 1 0 '/a'",
        "'a.jsonl' 2 0 '/a'",
        "'a.jsonl' 3 0 '/a'",
        "'a.jsonl' 4 0 '/a'",
        "'copy.jsonl' 1 0 '/a'",
    ];
    assert_eq!(table(&conn, BLOCK_PROJECTS_SQL), blocks);
}

/// Two writers of one session at once, against the contract of one writer at a time:
/// the writer that holds the session without a project reads the session's project
/// back when a line of its own names a directory. The first directory line gives the
/// project to every block of the session written without one, those of the other
/// writer included.
#[test]
fn a_writer_without_the_project_reads_it_back_with_its_next_directory() {
    let mut conn = indexed_db(&[FILE, "copy.jsonl"]);
    let tx = conn.transaction().expect("transaction");
    let mut models = ModelIds::default();
    let mut first = LineWriter::new(&tx, 1, SESSION).expect("writer");
    let mut second = LineWriter::new(&tx, 2, SESSION).expect("writer");
    for writer in [&mut first, &mut second] {
        for row in rows_of(&[&plain_line()], 0, FIRST_LINE) {
            writer.write(&tx, row, &mut models).expect("written");
        }
    }
    // Both writers hold the session without a project; the first gives it one.
    let mut changes = Vec::new();
    for (writer, cwd) in [(&mut first, "/a"), (&mut second, "/b")] {
        let before = tx.total_changes();
        for row in rows_of(&[&cwd_line(cwd)], OFFSET, FIRST) {
            writer.write(&tx, row, &mut models).expect("written");
        }
        changes.push(tx.total_changes() - before);
    }
    tx.commit().expect("commit");
    // A message, a project, the session and a block row each, and the blocks without a
    // project: both earlier ones for the first writer, none left for the second.
    assert_eq!(changes, [6, 4]);
    assert_eq!(table(&conn, SESSION_PROJECTS_SQL), ["'s-main' '/a' '/a'"]);
    let blocks = [
        "'a.jsonl' 1 0 '/a'".to_owned(),
        format!("'a.jsonl' {FIRST} 0 '/a'"),
        "'copy.jsonl' 1 0 '/a'".to_owned(),
        format!("'copy.jsonl' {FIRST} 0 '/a'"),
    ];
    assert_eq!(table(&conn, BLOCK_PROJECTS_SQL), blocks);
    // The second writer looked its directory up before it found the project set.
    let projects = ["1 '/a' NULL 'a'", "2 '/b' NULL 'b'"];
    assert_eq!(table(&conn, PROJECT_ROWS_SQL), projects);
}

/// Two writers of one session at once, against the contract of one writer at a time:
/// a block that the writer without the project writes after the other writer gave
/// the session one stays without a project until a line of its own names a
/// directory, which then gives the block the project of the session.
#[test]
fn a_writer_fills_its_later_blocks_with_the_project_of_the_session() {
    let mut conn = indexed_db(&[FILE, "copy.jsonl"]);
    let tx = conn.transaction().expect("transaction");
    let mut models = ModelIds::default();
    let mut first = LineWriter::new(&tx, 1, SESSION).expect("writer");
    let mut second = LineWriter::new(&tx, 2, SESSION).expect("writer");
    for writer in [&mut first, &mut second] {
        for row in rows_of(&[&plain_line()], 0, FIRST_LINE) {
            writer.write(&tx, row, &mut models).expect("written");
        }
    }
    for row in rows_of(&[&cwd_line("/a")], OFFSET, FIRST) {
        first.write(&tx, row, &mut models).expect("written");
    }
    let mut later = rows_of(&[&plain_line(), &cwd_line("/b")], OFFSET, FIRST).into_iter();
    let plain = later.next().expect("plain line");
    second.write(&tx, plain, &mut models).expect("written");
    let unfilled = [
        "'a.jsonl' 1 0 '/a'".to_owned(),
        format!("'a.jsonl' {FIRST} 0 '/a'"),
        "'copy.jsonl' 1 0 '/a'".to_owned(),
        format!("'copy.jsonl' {FIRST} 0 NULL"),
    ];
    assert_eq!(table(&tx, BLOCK_PROJECTS_SQL), unfilled);
    for row in later {
        second.write(&tx, row, &mut models).expect("written");
    }
    tx.commit().expect("commit");
    let blocks = [
        "'a.jsonl' 1 0 '/a'".to_owned(),
        format!("'a.jsonl' {FIRST} 0 '/a'"),
        "'copy.jsonl' 1 0 '/a'".to_owned(),
        format!("'copy.jsonl' {FIRST} 0 '/a'"),
        format!("'copy.jsonl' {} 0 '/a'", FIRST + 1),
    ];
    assert_eq!(table(&conn, BLOCK_PROJECTS_SQL), blocks);
    assert_eq!(table(&conn, SESSION_PROJECTS_SQL), ["'s-main' '/a' '/a'"]);
    let projects = ["1 '/a' NULL 'a'", "2 '/b' NULL 'b'"];
    assert_eq!(table(&conn, PROJECT_ROWS_SQL), projects);
}

#[test]
fn a_directory_in_the_place_of_a_stored_line_gives_no_project() {
    let mut conn = indexed_db(&[FILE]);
    let stored = r#"{"type":"user","dir":"/a","message":{"content":"t"}}"#;
    let other = r#"{"type":"user","cwd":"/a","message":{"content":"t"}}"#;
    write_batches(&mut conn, (1, SESSION), &[&[stored]]);
    let counts = write_batches(&mut conn, (1, SESSION), &[&[other]]);
    assert_eq!(counts, LineCounts::default());
    assert_eq!(table(&conn, SESSION_PROJECTS_SQL), ["'s-main' NULL NULL"]);
    assert_eq!(count(&conn, "projects"), 0);
}

#[test]
fn sessions_with_lookalike_directories_get_two_projects() {
    let cwds = ["/a/b-c", "/a/b/c", "/a/b-c", "/A/b-c", "/a/b-c/"];
    let files = ["1.jsonl", "2.jsonl", "3.jsonl", "4.jsonl", "5.jsonl"];
    let mut conn = indexed_db(&files);
    for ((file_id, uuid), cwd) in (1..).zip(["s-1", "s-2", "s-3", "s-4", "s-5"]).zip(cwds) {
        let lines = [plain_line(), cwd_line(cwd)];
        write_batches(&mut conn, (file_id, uuid), &[&refs(&lines)]);
    }
    let projects = [
        "1 '/a/b-c' NULL 'b-c'",
        "2 '/a/b/c' NULL 'c'",
        "3 '/A/b-c' NULL 'b-c'",
        "4 '/a/b-c/' NULL 'b-c'",
    ];
    assert_eq!(table(&conn, PROJECT_ROWS_SQL), projects);
    let sessions = "SELECT session_uuid, project_id FROM sessions ORDER BY id";
    let expected = ["'s-1' 1", "'s-2' 2", "'s-3' 1", "'s-4' 3", "'s-5' 4"];
    assert_eq!(table(&conn, sessions), expected);
    // The block written before the project was known gets the project of its session.
    let blocks = "SELECT s.session_uuid, b.project_id FROM content_blocks b \
                  JOIN sessions s ON s.id = b.session_id ORDER BY b.id";
    let expected = [
        "'s-1' 1", "'s-1' 1", "'s-2' 2", "'s-2' 2", "'s-3' 1", "'s-3' 1", "'s-4' 3", "'s-4' 3",
        "'s-5' 4", "'s-5' 4",
    ];
    assert_eq!(table(&conn, blocks), expected);
}

#[test]
fn blocks_get_the_project_once_it_is_known() {
    let mut conn = indexed_db(&["other.jsonl", FILE, "copy.jsonl"]);
    write_batches(&mut conn, (1, "s-other"), &[&refs(&[plain_line()])]);
    write_batches(&mut conn, (3, SESSION), &[&refs(&[plain_line()])]);
    let before = [plain_line(), plain_line()];
    let after = [cwd_line("/p"), plain_line()];
    write_batches(&mut conn, (2, SESSION), &[&refs(&before), &refs(&after)]);
    let blocks = [
        "'other.jsonl' 1 0 NULL",
        "'a.jsonl' 1 0 '/p'",
        "'a.jsonl' 2 0 '/p'",
        "'a.jsonl' 3 0 '/p'",
        "'a.jsonl' 4 0 '/p'",
        "'copy.jsonl' 1 0 '/p'",
    ];
    assert_eq!(table(&conn, BLOCK_PROJECTS_SQL), blocks);
    let sessions = ["'s-other' NULL NULL", "'s-main' '/p' '/p'"];
    assert_eq!(table(&conn, SESSION_PROJECTS_SQL), sessions);
    let mut explain = conn
        .prepare(&format!("EXPLAIN QUERY PLAN {FILL_BLOCK_PROJECTS_SQL}"))
        .expect("plan");
    let plan: Vec<String> = explain
        .query_map([1, 1], |row| row.get(3))
        .expect("plan rows")
        .collect::<Result<_, _>>()
        .expect("plan text");
    let index = "SEARCH content_blocks USING INDEX content_blocks_dup (session_id=?)";
    assert_eq!(plan, [index]);
}

#[test]
fn display_name_is_the_last_part_of_the_directory() {
    let names = [
        ("/a/b/c", "c"),
        ("/a/b/", "b"),
        ("/a//b//", "b"),
        ("C:\\x\\y", "y"),
        ("C:\\x\\y\\", "y"),
        ("C:/x\\y", "y"),
        ("C:\\", "C:"),
        ("relative", "relative"),
        ("/a/ ", " "),
        ("   ", "   "),
        ("/x\u{0}y", "x\u{0}y"),
        ("/", "/"),
        ("\\", "\\"),
        ("//\\", "//\\"),
    ];
    for (cwd, name) in names {
        assert_eq!(display_name(cwd), name, "{cwd:?}");
    }
}

#[test]
fn any_working_directory_gets_a_project_and_a_name() {
    let long = format!("/{}", "d".repeat(100_000));
    let cwds = [
        long.as_str(),
        "/x\u{0}y",
        "/x",
        "   ",
        "C:\\Users\\me\\proj",
        "/a/b/",
        "/",
    ];
    let files = [
        "1.jsonl", "2.jsonl", "3.jsonl", "4.jsonl", "5.jsonl", "6.jsonl", "7.jsonl",
    ];
    let mut conn = indexed_db(&files);
    for (file_id, cwd) in (1..).zip(cwds) {
        let uuid = format!("s-{file_id}");
        write_batches(&mut conn, (file_id, &uuid), &[&refs(&[cwd_line(cwd)])]);
    }
    let names = [&long[1..], "x\u{0}y", "x", "   ", "proj", "b", "/"];
    let expected: Vec<_> = (1..)
        .zip(cwds.iter().zip(names))
        .map(|(id, (cwd, name))| format!("{id} '{cwd}' NULL '{name}'"))
        .collect();
    assert_eq!(table(&conn, PROJECT_ROWS_SQL), expected);
    let sessions = "SELECT count(*) FROM sessions s JOIN projects p ON p.id = s.project_id \
                    WHERE s.cwd = p.cwd AND s.id = p.id";
    assert_eq!(table(&conn, sessions), ["7"]);
    assert!(table(&conn, "PRAGMA foreign_key_check").is_empty());
}

const SESSION_TIMES_SQL: &str = "SELECT session_uuid, first_ts, last_ts FROM sessions ORDER BY id";

/// A user line written at `ts`.
fn ts_line(ts: &str) -> String {
    message_line("user", None, Some(ts))
}

#[test]
fn first_and_last_times_are_the_smallest_and_largest() {
    let lines = [
        ts_line("1970-01-01T00:00:01Z"),
        message_line("assistant", None, Some("1969-12-31T23:59:59.250Z")),
        plain_line(),
        ts_line("yesterday"),
        r#"{"type":"ai-title","aiTitle":"t","timestamp":"1960-01-01T00:00:00Z"}"#.to_owned(),
        message_line("assistant", None, Some("1970-01-01T00:01:00Z")),
        ts_line("1970-01-01T00:00:30Z"),
    ];
    let mut conn = indexed_db(&[FILE]);
    write_batches(&mut conn, (1, SESSION), &[&refs(&lines)]);
    assert_eq!(table(&conn, SESSION_TIMES_SQL), ["'s-main' -750 60000"]);
}

#[test]
fn a_single_time_is_the_first_and_the_last() {
    let mut conn = indexed_db(&[FILE, "other.jsonl"]);
    let lines = [plain_line(), ts_line("1970-01-01T00:00:02Z"), plain_line()];
    write_batches(&mut conn, (1, SESSION), &[&refs(&lines)]);
    let other = [ts_line("1970-01-01T00:00:07Z")];
    write_batches(&mut conn, (2, "s-other"), &[&refs(&other)]);
    let times = ["'s-main' 2000 2000", "'s-other' 7000 7000"];
    assert_eq!(table(&conn, SESSION_TIMES_SQL), times);
}

#[test]
fn rows_without_a_time_leave_the_times_empty() {
    let mut conn = indexed_db(&[FILE]);
    let lines = [
        plain_line(),
        ts_line("not a time"),
        ts_line(""),
        r#"{"type":"custom-title","customTitle":"t"}"#.to_owned(),
    ];
    let counts = write_batches(&mut conn, (1, SESSION), &[&refs(&lines)]);
    assert_eq!(counts.messages, 4);
    assert_eq!(table(&conn, SESSION_TIMES_SQL), ["'s-main' NULL NULL"]);
}

#[test]
fn times_only_widen_across_batches_files_and_passes() {
    let mut conn = indexed_db(&[FILE, "copy.jsonl"]);
    let first = [
        ts_line("1970-01-01T00:00:01Z"),
        ts_line("1970-01-01T00:00:02Z"),
    ];
    let second = [ts_line("1970-01-01T00:00:00.5Z")];
    let third = [ts_line("1970-01-01T00:00:01.5Z")];
    let batches = [refs(&first), refs(&second), refs(&third)];
    write_batches(
        &mut conn,
        (1, SESSION),
        &batches.each_ref().map(Vec::as_slice),
    );
    assert_eq!(table(&conn, SESSION_TIMES_SQL), ["'s-main' 500 2000"]);
    // The file read again from its start, with a later line after.
    let mut whole = [&first[..], &second, &third].concat();
    whole.push(ts_line("1970-01-01T00:00:03Z"));
    write_batches(&mut conn, (1, SESSION), &[&refs(&whole)]);
    assert_eq!(table(&conn, SESSION_TIMES_SQL), ["'s-main' 500 3000"]);
    let before = dump(&conn);
    write_batches(&mut conn, (1, SESSION), &[&refs(&whole)]);
    assert_eq!(dump(&conn), before);
    // Other times in the places of stored lines change nothing.
    let other: Vec<_> = whole
        .iter()
        .map(|line| line.replace("1970", "1971"))
        .collect();
    write_batches(&mut conn, (1, SESSION), &[&refs(&other)]);
    assert_eq!(dump(&conn), before);
    write_batches(
        &mut conn,
        (2, SESSION),
        &[&refs(&[ts_line("1970-01-01T00:00:00.1Z")])],
    );
    assert_eq!(table(&conn, SESSION_TIMES_SQL), ["'s-main' 100 3000"]);
}

const SESSION_TITLES_SQL: &str =
    "SELECT session_uuid, title, title_source FROM sessions ORDER BY id";

/// A title record of the type `kind`, with `text` under its key when given.
fn title_line(kind: &str, text: Option<&str>) -> String {
    let key = match kind {
        "ai-title" => "aiTitle",
        "custom-title" => "customTitle",
        _ => "agentName",
    };
    let mut line = json!({ "type": kind });
    if let Some(text) = text {
        line[key] = json!(text);
    }
    line.to_string()
}

fn ai(text: &str) -> String {
    title_line("ai-title", Some(text))
}

fn custom(text: &str) -> String {
    title_line("custom-title", Some(text))
}

/// Writes each of `sessions`, batch by batch, to a file and a session of its own,
/// `s-1` in `1.jsonl` on; returns the title and title source of each session.
fn titles_of(sessions: &[&[&[String]]]) -> Vec<String> {
    let files: Vec<_> = (1..=sessions.len()).map(|n| format!("{n}.jsonl")).collect();
    let mut conn = indexed_db(&refs(&files));
    for (file_id, batches) in (1..).zip(sessions) {
        let uuid = format!("s-{file_id}");
        let lines: Vec<_> = batches.iter().map(|batch| refs(batch)).collect();
        let lines: Vec<_> = lines.iter().map(Vec::as_slice).collect();
        write_batches(&mut conn, (file_id, &uuid), &lines);
    }
    let titles = "SELECT title, title_source FROM sessions ORDER BY id";
    table(&conn, titles)
}

#[test]
fn title_prefers_the_last_custom_title_then_the_last_ai_title() {
    let sessions: [&[&[String]]; 8] = [
        &[&[plain_line(), ai("A")]],
        &[&[custom("C")]],
        &[&[ai("A"), custom("C")]],
        &[&[custom("C"), ai("A")]],
        &[&[custom("C1"), plain_line(), custom("C2")]],
        &[&[ai("A1"), ai("A2")]],
        &[&[ai("A1"), custom("C"), ai("A2")]],
        &[&[plain_line()]],
    ];
    let expected = [
        "'A' 'ai'",
        "'C' 'custom'",
        "'C' 'custom'",
        "'C' 'custom'",
        "'C2' 'custom'",
        "'A2' 'ai'",
        "'C' 'custom'",
        "NULL NULL",
    ];
    assert_eq!(titles_of(&sessions), expected);
}

#[test]
fn title_rules_hold_across_batches_and_passes() {
    let sessions: [&[&[String]]; 6] = [
        &[&[custom("C")], &[ai("A")]],
        &[&[ai("A")], &[custom("C")]],
        &[&[custom("C1")], &[plain_line()], &[custom("C2")]],
        &[&[ai("A1")], &[ai("A2")]],
        &[&[ai("A1"), custom("C")], &[ai("A2")]],
        &[&[ai("A")], &[plain_line()]],
    ];
    let expected = [
        "'C' 'custom'",
        "'C' 'custom'",
        "'C2' 'custom'",
        "'A2' 'ai'",
        "'C' 'custom'",
        "'A' 'ai'",
    ];
    assert_eq!(titles_of(&sessions), expected);
    // A later pass that reads the file again from its start.
    let mut conn = indexed_db(&[FILE, "copy.jsonl"]);
    write_batches(&mut conn, (1, "s-1"), &[&refs(&[custom("C")])]);
    write_batches(&mut conn, (2, "s-2"), &[&refs(&[ai("A1")])]);
    write_batches(&mut conn, (1, "s-1"), &[&refs(&[custom("C"), ai("A")])]);
    write_batches(&mut conn, (2, "s-2"), &[&refs(&[ai("A1"), ai("A2")])]);
    let titles = ["'s-1' 'C' 'custom'", "'s-2' 'A2' 'ai'"];
    assert_eq!(table(&conn, SESSION_TITLES_SQL), titles);
    // Stored lines, or other titles in their places, change nothing.
    let before = dump(&conn);
    write_batches(&mut conn, (2, "s-2"), &[&refs(&[ai("A1")])]);
    write_batches(&mut conn, (2, "s-2"), &[&refs(&[ai("B1"), ai("B2")])]);
    assert_eq!(dump(&conn), before);
}

#[test]
fn agent_names_and_empty_titles_leave_the_title_alone() {
    let sessions: [&[&[String]]; 4] = [
        &[&[
            ai("A"),
            title_line("agent-name", Some("helper")),
            custom(""),
            title_line("custom-title", None),
            ai(""),
            title_line("ai-title", None),
        ]],
        &[&[title_line("agent-name", Some("helper"))]],
        &[&[ai("A"), custom("  ")]],
        &[&[custom("C"), ai(" ")]],
    ];
    let expected = ["'A' 'ai'", "NULL NULL", "'  ' 'custom'", "'C' 'custom'"];
    assert_eq!(titles_of(&sessions), expected);
}

#[test]
fn long_titles_are_cut_on_a_character_boundary() {
    let limit = STORED_LIMIT;
    let across = format!("{}\u{1F600}tail", "a".repeat(limit - 2));
    let whole = "b".repeat(limit);
    let over = "c".repeat(limit + 1);
    let mut conn = indexed_db(&["1.jsonl", "2.jsonl", "3.jsonl", "4.jsonl"]);
    let titles = [custom(&across), ai(&whole), custom(&over), ai("x\u{0}y")];
    for (file_id, line) in (1..).zip(titles) {
        let uuid = format!("s-{file_id}");
        write_batches(&mut conn, (file_id, &uuid), &[&[line.as_str()]]);
    }
    let mut stmt = conn
        .prepare("SELECT title FROM sessions ORDER BY id")
        .expect("query");
    let stored: Vec<String> = stmt
        .query_map([], |row| row.get(0))
        .expect("rows")
        .collect::<Result<_, _>>()
        .expect("titles");
    let expected = [
        "a".repeat(limit - 2),
        whole,
        "c".repeat(limit),
        "x\u{0}y".to_owned(),
    ];
    assert_eq!(stored, expected);
}

#[test]
fn title_sources_are_the_ones_the_schema_takes() {
    let sessions: [&[&[String]]; 2] = [&[&[ai("A")]], &[&[custom("C")]]];
    assert_eq!(titles_of(&sessions), ["'A' 'ai'", "'C' 'custom'"]);
    let conn = indexed_db(&[]);
    conn.execute("INSERT INTO sessions (session_uuid) VALUES ('s')", [])
        .expect("session");
    for source in ["custom", "ai"] {
        let set = "UPDATE sessions SET title_source = ?1";
        assert_eq!(conn.execute(set, [source]), Ok(1));
    }
    let refused = conn.execute("UPDATE sessions SET title_source = 'ai-title'", []);
    assert!(refused.is_err(), "the schema checks the title source");
}

#[test]
fn a_session_in_two_files_takes_the_rules_from_both() {
    let mut conn = indexed_db(&[FILE, "copy.jsonl", "3.jsonl", "4.jsonl"]);
    let first = [
        message_line("user", Some("/a"), Some("1970-01-01T00:00:10Z")),
        custom("C"),
        message_line("assistant", Some("/a"), Some("1970-01-01T00:00:20Z")),
    ];
    let second = [
        message_line("user", Some("/b"), Some("1970-01-01T00:00:05Z")),
        ai("A"),
        message_line("assistant", Some("/b"), Some("1970-01-01T00:00:30Z")),
    ];
    write_batches(&mut conn, (1, SESSION), &[&refs(&first)]);
    write_batches(&mut conn, (2, SESSION), &[&refs(&second)]);
    // Generated titles in two files: the file written last wins.
    write_batches(&mut conn, (3, "s-2"), &[&refs(&[ai("late")])]);
    write_batches(&mut conn, (4, "s-2"), &[&refs(&[ai("early")])]);
    let rules = "SELECT s.session_uuid, f.rel_path, p.cwd, s.cwd, s.first_ts, s.last_ts, \
                 s.title, s.title_source FROM sessions s JOIN files f ON f.id = s.file_id \
                 LEFT JOIN projects p ON p.id = s.project_id ORDER BY s.id";
    let expected = [
        "'s-main' 'a.jsonl' '/a' '/a' 5000 30000 'C' 'custom'",
        "'s-2' '3.jsonl' NULL NULL NULL NULL 'early' 'ai'",
    ];
    assert_eq!(table(&conn, rules), expected);
    assert_eq!(table(&conn, PROJECT_ROWS_SQL), ["1 '/a' NULL 'a'"]);
}

#[test]
fn a_batch_without_new_rows_leaves_the_session_row_alone() {
    let mut conn = indexed_db(&[FILE]);
    let lines = [ts_line("1970-01-01T00:00:01Z"), ai("A")];
    let mut models = ModelIds::default();
    let tx = conn.transaction().expect("transaction");
    let mut writer = LineWriter::new(&tx, 1, SESSION).expect("writer");
    let mut changes = Vec::new();
    for _ in 0..2 {
        for row in rows_of(&refs(&lines), 0, FIRST_LINE) {
            writer.write(&tx, row, &mut models).expect("written");
        }
        let before = tx.total_changes();
        writer.end_batch(&tx).expect("session written");
        changes.push(tx.total_changes() - before);
    }
    // The times and the title once; the lines written again add nothing to write.
    assert_eq!(changes, [2, 0]);
    tx.commit().expect("commit");
    let session = "SELECT first_ts, last_ts, title, title_source FROM sessions";
    assert_eq!(table(&conn, session), ["1000 1000 'A' 'ai'"]);
}

/// Two writers of one session at once, against the contract of one writer at a time:
/// the writer that holds the session without a project writes its later blocks
/// without one, and nothing fills them in while no line of its own names a directory.
#[test]
fn a_writer_without_the_project_writes_later_blocks_without_one() {
    let mut conn = indexed_db(&[FILE, "copy.jsonl"]);
    let tx = conn.transaction().expect("transaction");
    let mut models = ModelIds::default();
    let mut writers = [1, 2].map(|file_id| LineWriter::new(&tx, file_id, SESSION).expect("writer"));
    // The second writer opens the session, the first gives it a project, the second
    // writes on.
    let steps = [
        (1, plain_line(), 0, FIRST_LINE),
        (0, cwd_line("/a"), 0, FIRST_LINE),
        (1, plain_line(), OFFSET, FIRST),
    ];
    for (writer, line, offset, number) in steps {
        for row in rows_of(&[&line], offset, number) {
            writers[writer]
                .write(&tx, row, &mut models)
                .expect("written");
        }
    }
    tx.commit().expect("commit");
    assert_eq!(table(&conn, SESSION_PROJECTS_SQL), ["'s-main' '/a' '/a'"]);
    let blocks = [
        "'a.jsonl' 1 0 '/a'".to_owned(),
        "'copy.jsonl' 1 0 '/a'".to_owned(),
        format!("'copy.jsonl' {FIRST} 0 NULL"),
    ];
    assert_eq!(table(&conn, BLOCK_PROJECTS_SQL), blocks);
}

#[test]
fn a_batch_committed_without_its_end_is_written_with_the_next_end() {
    let mut conn = indexed_db(&[FILE]);
    let mut models = ModelIds::default();
    let batches = [
        [ts_line("1970-01-01T00:00:01Z"), custom("X")],
        [ts_line("1970-01-01T00:00:02Z"), plain_line()],
        [ts_line("1970-01-01T00:00:03Z"), ai("Y")],
    ];
    let session = "SELECT first_ts, last_ts, title, title_source FROM sessions";
    let expected = [
        "NULL NULL NULL NULL",
        "1000 2000 'X' 'custom'",
        "1000 2000 'X' 'custom'",
    ];
    let mut writer = None;
    let (mut offset, mut first) = (0, FIRST_LINE);
    for (index, (lines, expected)) in batches.iter().zip(expected).enumerate() {
        let tx = conn.transaction().expect("transaction");
        let writer =
            writer.get_or_insert_with(|| LineWriter::new(&tx, 1, SESSION).expect("writer"));
        for row in rows_of(&refs(lines), offset, first) {
            writer.write(&tx, row, &mut models).expect("written");
        }
        // Only the second batch ends with the session write.
        if index == 1 {
            writer.end_batch(&tx).expect("session written");
        }
        tx.commit().expect("commit");
        assert_eq!(table(&conn, session), [expected], "batch {index}");
        offset += u64::try_from(text_of(&refs(lines)).len()).expect("small");
        first += u64::try_from(lines.len()).expect("small");
    }
    // The writer is dropped before the last batch is ended: its time and title are lost.
    drop(writer);
    assert_eq!(table(&conn, session), ["1000 2000 'X' 'custom'"]);
}

#[test]
fn titles_of_other_sources_give_way_to_generated_and_custom_ones() {
    let sources = ["first_prompt", "none", "agent_name", "ai", "custom"];
    let rounds = [
        (
            ai("A"),
            [
                "'first_prompt' 'A' 'ai'",
                "'none' 'A' 'ai'",
                "'agent_name' 'A' 'ai'",
                "'ai' 'A' 'ai'",
                "'custom' 'pre' 'custom'",
            ],
        ),
        (
            custom("C"),
            [
                "'first_prompt' 'C' 'custom'",
                "'none' 'C' 'custom'",
                "'agent_name' 'C' 'custom'",
                "'ai' 'C' 'custom'",
                "'custom' 'C' 'custom'",
            ],
        ),
    ];
    let files = sources.map(|source| format!("{source}.jsonl"));
    for (line, expected) in rounds {
        let mut conn = indexed_db(&refs(&files));
        for (file_id, source) in (1..).zip(sources) {
            let preset = "INSERT INTO sessions (session_uuid, title, title_source) \
                          VALUES (?1, 'pre', ?1)";
            conn.execute(preset, [source]).expect("titled session");
            write_batches(&mut conn, (file_id, source), &[&[line.as_str()]]);
        }
        assert_eq!(table(&conn, SESSION_TITLES_SQL), expected);
    }
}

/// Counts the commits of `conn` and takes each one back when `refuse` is set.
pub(super) fn count_commits(conn: &mut Connection, refuse: bool) -> Arc<AtomicUsize> {
    refuse_commits_from(conn, if refuse { 1 } else { usize::MAX })
}

/// Counts the commits of `conn` and takes back the one numbered `first_refused`,
/// counting from 1, and each one after it.
pub(super) fn refuse_commits_from(conn: &mut Connection, first_refused: usize) -> Arc<AtomicUsize> {
    let commits = Arc::new(AtomicUsize::new(0));
    let seen = Arc::clone(&commits);
    conn.commit_hook(Some(move || {
        seen.fetch_add(1, Ordering::SeqCst) + 1 >= first_refused
    }))
    .expect("hook");
    commits
}

#[test]
fn side_chain_lines_count_in_the_project_and_time_span_of_a_session() {
    let side_line = |timestamp: &str| {
        json!({
            "type": "user",
            "isSidechain": true,
            "cwd": "/side",
            "timestamp": timestamp,
            "message": {"content": "t"},
        })
        .to_string()
    };
    // Side chain lines come first and last, with the earliest and the latest time.
    let first = side_line("1970-01-01T00:00:01Z");
    let main = message_line("user", Some("/main"), Some("1970-01-01T00:00:05Z"));
    let last = side_line("1970-01-01T00:00:09Z");
    let mut conn = indexed_db(&[FILE]);
    write_batches(&mut conn, (1, SESSION), &[&[&first, &main, &last]]);
    let project = ["'s-main' '/side' '/side'"];
    assert_eq!(table(&conn, SESSION_PROJECTS_SQL), project);
    assert_eq!(table(&conn, SESSION_TIMES_SQL), ["'s-main' 1000 9000"]);
}

#[test]
fn a_cut_title_holds_no_more_memory_than_it_keeps() {
    let mut long = String::with_capacity(2 * STORED_LIMIT);
    long.push_str(&"t".repeat(STORED_LIMIT + 10));
    let stored = stored_title(Sensitive::new(long)).into_inner();
    assert_eq!(stored.len(), STORED_LIMIT);
    assert!(stored.capacity() <= STORED_LIMIT, "{}", stored.capacity());
}
