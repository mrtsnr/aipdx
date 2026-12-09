//! Shape of the created schema, compared with an independent description, and the
//! constraints that guard it.

use std::collections::BTreeSet;

use rusqlite::{Connection, ErrorCode, params};

use super::{
    INDEXES, LIVE_FILE_BY_PATH, LIVE_FILE_CONDITION, LIVE_FILE_CONFLICT_TARGET, MIGRATIONS,
    MIN_SQLITE_VERSION, ObjectKind, SCHEMA_OBJECTS, SCHEMA_VERSION, SqliteVersion, TABLES,
    TRIGGERS, UNIQUE_INDEXES, UniqueIndex, VIEWS,
};
use crate::index::migrate::migrate;
use crate::issue::{IssueCategory, IssueCode};

/// `(name, declared type, NOT NULL, default expression, position in the primary key)`.
type Column = (&'static str, &'static str, bool, Option<&'static str>, u32);

/// `(table, WITHOUT ROWID, columns)`.
type Table = (&'static str, bool, &'static [Column]);

/// `(name, table, unique, condition of a partial index, indexed columns with sort
/// order)`.
type Index = (
    &'static str,
    &'static str,
    bool,
    Option<&'static str>,
    &'static [(&'static str, bool)],
);

/// `(table, column, referenced table, referenced column, ON DELETE action)`.
type ForeignKey = (
    &'static str,
    &'static str,
    &'static str,
    &'static str,
    &'static str,
);

const INT: &str = "INTEGER";
const TXT: &str = "TEXT";
const REAL: &str = "REAL";
const ZERO: Option<&str> = Some("0");

// A WITHOUT ROWID primary key is NOT NULL even without the keyword.
const META: &[Column] = &[("key", TXT, true, None, 1), ("value", TXT, true, None, 0)];
const SOURCES: &[Column] = &[
    ("id", INT, false, None, 1),
    ("root_path", TXT, true, None, 0),
    ("origin", TXT, true, None, 0),
    ("enabled", INT, true, Some("1"), 0),
    ("added_at", INT, true, None, 0),
    ("last_scan_at", INT, false, None, 0),
];
const FILES: &[Column] = &[
    ("id", INT, false, None, 1),
    ("source_id", INT, true, None, 0),
    ("rel_path", TXT, true, None, 0),
    ("kind", TXT, true, None, 0),
    ("generation", INT, true, ZERO, 0),
    ("session_id", INT, false, None, 0),
    ("size", INT, false, None, 0),
    ("mtime_ns", INT, false, None, 0),
    ("file_key", TXT, false, None, 0),
    ("head_hash", INT, false, None, 0),
    ("indexed_offset", INT, true, ZERO, 0),
    ("indexed_lines", INT, true, ZERO, 0),
    ("anchor_hash", INT, false, None, 0),
    ("bad_lines", INT, true, ZERO, 0),
    ("status", TXT, true, Some("'pending'"), 0),
    ("parser_version", INT, true, ZERO, 0),
    ("last_indexed_at", INT, false, None, 0),
];
const PARSE_ERRORS: &[Column] = &[
    ("file_id", INT, true, None, 1),
    ("byte_offset", INT, true, None, 2),
    ("category", TXT, true, None, 0),
    ("line", INT, true, None, 0),
    ("column", INT, true, None, 0),
    ("code", TXT, true, None, 0),
    ("version", TXT, false, None, 0),
];
const PROJECTS: &[Column] = &[
    ("id", INT, false, None, 1),
    ("cwd", TXT, true, None, 0),
    ("slug", TXT, false, None, 0),
    ("display_name", TXT, true, None, 0),
];
const MODELS: &[Column] = &[
    ("id", INT, false, None, 1),
    ("raw_name", TXT, true, None, 0),
];
const SESSIONS: &[Column] = &[
    ("id", INT, false, None, 1),
    ("session_uuid", TXT, true, None, 0),
    ("agent_id", TXT, true, Some("''"), 0),
    ("parent_id", INT, false, None, 0),
    ("file_id", INT, false, None, 0),
    ("project_id", INT, false, None, 0),
    ("cwd", TXT, false, None, 0),
    ("git_branch", TXT, false, None, 0),
    ("config_root", TXT, false, None, 0),
    ("first_ts", INT, false, None, 0),
    ("last_ts", INT, false, None, 0),
    ("title", TXT, false, None, 0),
    ("title_source", TXT, false, None, 0),
    ("cli_version", TXT, false, None, 0),
    ("msg_count", INT, true, ZERO, 0),
    ("user_msg_count", INT, true, ZERO, 0),
    ("assistant_msg_count", INT, true, ZERO, 0),
    ("tool_use_count", INT, true, ZERO, 0),
    ("subagent_count", INT, true, ZERO, 0),
    ("in_tok", INT, true, ZERO, 0),
    ("out_tok", INT, true, ZERO, 0),
    ("cw5m_tok", INT, true, ZERO, 0),
    ("cw1h_tok", INT, true, ZERO, 0),
    ("cr_tok", INT, true, ZERO, 0),
    ("cost_usd", REAL, false, None, 0),
    ("cost_status", TXT, false, None, 0),
    ("models_json", TXT, false, None, 0),
    ("source_gone", INT, true, ZERO, 0),
    ("has_incomplete", INT, true, ZERO, 0),
    ("copy_of", INT, false, None, 0),
];
const MESSAGES: &[Column] = &[
    ("id", INT, false, None, 1),
    ("session_id", INT, true, None, 0),
    ("file_id", INT, true, None, 0),
    ("line_no", INT, true, None, 0),
    ("byte_offset", INT, true, None, 0),
    ("byte_len", INT, true, None, 0),
    ("line_hash", INT, false, None, 0),
    ("uuid", TXT, false, None, 0),
    ("parent_uuid", TXT, false, None, 0),
    ("type", TXT, true, None, 0),
    ("subtype", TXT, false, None, 0),
    ("role", TXT, false, None, 0),
    ("origin_kind", TXT, false, None, 0),
    ("is_sidechain", INT, true, ZERO, 0),
    ("is_meta", INT, true, ZERO, 0),
    ("is_compact_summary", INT, true, ZERO, 0),
    ("is_copy", INT, true, ZERO, 0),
    ("carried", INT, true, ZERO, 0),
    ("ts", INT, false, None, 0),
    ("model_id", INT, false, None, 0),
    ("effort", TXT, false, None, 0),
    ("api_message_id", TXT, false, None, 0),
    ("request_id", TXT, false, None, 0),
    ("usage_key", TXT, false, None, 0),
    ("in_tok", INT, false, None, 0),
    ("out_tok", INT, false, None, 0),
    ("cw_tok", INT, false, None, 0),
    ("cw5m_tok", INT, false, None, 0),
    ("cw1h_tok", INT, false, None, 0),
    ("cr_tok", INT, false, None, 0),
    ("speed", TXT, false, None, 0),
    ("service_tier", TXT, false, None, 0),
    ("geo", TXT, false, None, 0),
    ("logged_cost_usd", REAL, false, None, 0),
    ("stop_reason", TXT, false, None, 0),
    ("refusal_category", TXT, false, None, 0),
    ("iterations_json", TXT, false, None, 0),
    ("is_final", INT, true, ZERO, 0),
];
const CONTENT_BLOCKS: &[Column] = &[
    ("id", INT, false, None, 1),
    ("message_id", INT, true, None, 0),
    ("block_index", INT, true, None, 0),
    ("kind", TXT, true, None, 0),
    ("session_id", INT, true, None, 0),
    ("project_id", INT, false, None, 0),
    ("ts", INT, false, None, 0),
    ("role", TXT, false, None, 0),
    ("is_subagent", INT, true, ZERO, 0),
    ("tool_name", TXT, false, None, 0),
    ("tool_use_id", TXT, false, None, 0),
    ("is_error", INT, false, None, 0),
    ("is_copy", INT, true, ZERO, 0),
    ("text", TXT, false, None, 0),
    ("text_len", INT, true, ZERO, 0),
    ("truncated", INT, true, ZERO, 0),
    ("text_hash", INT, false, None, 0),
    ("fts_state", INT, true, ZERO, 0),
    ("doc_id", INT, false, None, 0),
];

const EXPECTED_TABLES: [Table; 9] = [
    ("meta", true, META),
    ("sources", false, SOURCES),
    ("files", false, FILES),
    ("parse_errors", true, PARSE_ERRORS),
    ("projects", false, PROJECTS),
    ("models", false, MODELS),
    ("sessions", false, SESSIONS),
    ("messages", false, MESSAGES),
    ("content_blocks", false, CONTENT_BLOCKS),
];

const ASC: bool = false;
const DESC: bool = true;

/// Indexes written in the schema; the automatic ones of UNIQUE and PRIMARY KEY
/// constraints are listed separately below.
const EXPECTED_INDEXES: [Index; 18] = [
    (
        "files_live",
        "files",
        true,
        Some("status <> 'superseded'"),
        &[("source_id", ASC), ("rel_path", ASC)],
    ),
    (
        "files_not_ok",
        "files",
        false,
        Some("status <> 'ok'"),
        &[("status", ASC)],
    ),
    (
        "files_path",
        "files",
        false,
        None,
        &[("source_id", ASC), ("rel_path", ASC)],
    ),
    (
        "files_session",
        "files",
        false,
        Some("session_id IS NOT NULL"),
        &[("session_id", ASC)],
    ),
    (
        "sessions_recent",
        "sessions",
        false,
        Some("agent_id = ''"),
        &[("last_ts", DESC), ("id", DESC)],
    ),
    (
        "sessions_project_recent",
        "sessions",
        false,
        Some("agent_id = ''"),
        &[("project_id", ASC), ("last_ts", DESC), ("id", DESC)],
    ),
    (
        "sessions_parent",
        "sessions",
        false,
        Some("parent_id IS NOT NULL"),
        &[("parent_id", ASC)],
    ),
    (
        "sessions_file",
        "sessions",
        false,
        Some("file_id IS NOT NULL"),
        &[("file_id", ASC)],
    ),
    (
        "sessions_project",
        "sessions",
        false,
        Some("project_id IS NOT NULL"),
        &[("project_id", ASC)],
    ),
    (
        "sessions_copy_of",
        "sessions",
        false,
        Some("copy_of IS NOT NULL"),
        &[("copy_of", ASC)],
    ),
    (
        "messages_session_order",
        "messages",
        false,
        None,
        &[("session_id", ASC), ("ts", ASC), ("id", ASC)],
    ),
    (
        "messages_usage_key",
        "messages",
        false,
        Some("usage_key IS NOT NULL"),
        &[("usage_key", ASC)],
    ),
    (
        "messages_uuid",
        "messages",
        false,
        Some("uuid IS NOT NULL"),
        &[("uuid", ASC)],
    ),
    (
        "messages_api_msg",
        "messages",
        false,
        Some("api_message_id IS NOT NULL"),
        &[("api_message_id", ASC)],
    ),
    (
        "content_blocks_doc",
        "content_blocks",
        true,
        Some("doc_id IS NOT NULL"),
        &[("doc_id", ASC)],
    ),
    (
        "content_blocks_pending",
        "content_blocks",
        false,
        Some("fts_state = 0"),
        &[("ts", ASC), ("id", ASC)],
    ),
    (
        "content_blocks_tool",
        "content_blocks",
        false,
        Some("tool_name IS NOT NULL"),
        &[("tool_name", ASC), ("ts", ASC)],
    ),
    (
        "content_blocks_dup",
        "content_blocks",
        false,
        None,
        &[("session_id", ASC), ("text_hash", ASC)],
    ),
];

/// `(table, unique column set)` of UNIQUE and composite PRIMARY KEY constraints.
const EXPECTED_UNIQUE: [(&str, &[&str]); 10] = [
    ("meta", &["key"]),
    ("sources", &["root_path"]),
    ("parse_errors", &["file_id", "byte_offset"]),
    ("projects", &["cwd"]),
    ("models", &["raw_name"]),
    ("sessions", &["session_uuid", "agent_id"]),
    ("messages", &["file_id", "byte_offset"]),
    ("content_blocks", &["message_id", "block_index"]),
    ("files", &["source_id", "rel_path"]),
    ("content_blocks", &["doc_id"]),
];

const EXPECTED_FOREIGN_KEYS: [ForeignKey; 11] = [
    ("files", "source_id", "sources", "id", "CASCADE"),
    ("files", "session_id", "sessions", "id", "SET NULL"),
    ("parse_errors", "file_id", "files", "id", "CASCADE"),
    ("sessions", "parent_id", "sessions", "id", "SET NULL"),
    ("sessions", "file_id", "files", "id", "SET NULL"),
    ("sessions", "project_id", "projects", "id", "NO ACTION"),
    ("sessions", "copy_of", "sessions", "id", "SET NULL"),
    ("messages", "session_id", "sessions", "id", "CASCADE"),
    ("messages", "file_id", "files", "id", "CASCADE"),
    ("messages", "model_id", "models", "id", "NO ACTION"),
    ("content_blocks", "message_id", "messages", "id", "CASCADE"),
];

/// Tables of later schema versions that must not exist yet.
const LATER_TABLES: [&str; 13] = [
    "search_fts",
    "usage_events",
    "cost_state_snapshots",
    "session_days",
    "usage_daily",
    "dirty_days",
    "dirty_sessions",
    "canary_stats",
    "price_sources",
    "model_prices",
    "model_aliases",
    "effective_prices",
    "usage_cost_calc",
];

fn migrated() -> Connection {
    let mut conn = Connection::open_in_memory().expect("in-memory database");
    conn.pragma_update(None, "foreign_keys", true)
        .expect("foreign keys on");
    migrate(&mut conn).expect("migration");
    conn
}

fn strings(conn: &Connection, sql: &str, param: &str) -> Vec<String> {
    let mut stmt = conn.prepare(sql).expect("prepare");
    stmt.query_map([param], |row| row.get(0))
        .expect("query")
        .collect::<Result<_, _>>()
        .expect("rows")
}

fn columns(conn: &Connection, table: &str) -> Vec<(String, String, bool, Option<String>, u32)> {
    let mut stmt = conn
        .prepare("SELECT name, type, \"notnull\", dflt_value, pk FROM pragma_table_info(?1)")
        .expect("prepare");
    stmt.query_map([table], |row| {
        Ok((
            row.get(0)?,
            row.get(1)?,
            row.get(2)?,
            row.get(3)?,
            row.get(4)?,
        ))
    })
    .expect("query")
    .collect::<Result<_, _>>()
    .expect("rows")
}

#[test]
fn creates_exactly_the_listed_tables_and_indexes() {
    let conn = migrated();
    let tables: BTreeSet<String> = strings(
        &conn,
        "SELECT name FROM sqlite_master WHERE type = ?1",
        "table",
    )
    .into_iter()
    .collect();
    let expected: BTreeSet<String> = EXPECTED_TABLES
        .iter()
        .map(|table| table.0.to_owned())
        .collect();
    assert_eq!(tables, expected);
    let listed: BTreeSet<String> = TABLES.iter().map(|&name| name.to_owned()).collect();
    assert_eq!(listed, expected);

    let indexes: BTreeSet<String> = strings(
        &conn,
        "SELECT name FROM sqlite_master WHERE type = ?1 AND sql IS NOT NULL",
        "index",
    )
    .into_iter()
    .collect();
    let expected: BTreeSet<String> = EXPECTED_INDEXES
        .iter()
        .map(|index| index.0.to_owned())
        .collect();
    assert_eq!(indexes, expected);
    let listed: BTreeSet<String> = INDEXES.iter().map(|&name| name.to_owned()).collect();
    assert_eq!(listed, expected);

    for kind in ["view", "trigger"] {
        let objects = strings(
            &conn,
            "SELECT name FROM sqlite_master WHERE type = ?1",
            kind,
        );
        assert!(objects.is_empty(), "unexpected {kind}: {objects:?}");
    }
    assert!(VIEWS.is_empty() && TRIGGERS.is_empty());
}

#[test]
fn every_listed_object_has_its_kind_in_the_created_schema() {
    let conn = migrated();
    let kinds = [
        (ObjectKind::Table, "table"),
        (ObjectKind::Index, "index"),
        (ObjectKind::View, "view"),
        (ObjectKind::Trigger, "trigger"),
    ];
    for (kind, text) in kinds {
        assert_eq!(kind.as_str(), text);
    }
    let mut listed = 0;
    for (kind, names) in SCHEMA_OBJECTS {
        for name in names {
            let found = strings(
                &conn,
                "SELECT type FROM sqlite_master WHERE name = ?1",
                name,
            );
            assert_eq!(found, [kind.as_str()], "{name}");
            listed += 1;
        }
    }
    assert_eq!(listed, TABLES.len() + INDEXES.len());
}

#[test]
fn every_named_unique_index_is_listed_with_its_definition() {
    let conn = migrated();
    let mut found = Vec::new();
    for (name, table, unique, condition, columns) in EXPECTED_INDEXES {
        if unique {
            let columns: Vec<&str> = columns.iter().map(|&(column, _)| column).collect();
            found.push((name, table, columns, condition.is_some()));
        }
    }
    let listed: Vec<(&str, &str, Vec<&str>, bool)> = UNIQUE_INDEXES
        .iter()
        .map(
            |&UniqueIndex {
                 name,
                 table,
                 columns,
                 partial,
             }| (name, table, columns.to_vec(), partial),
        )
        .collect();
    assert_eq!(listed, found);
    // Every unique index written in the schema, counted from SQLite's own list.
    let created: i64 = conn
        .query_row(
            "SELECT count(*) FROM sqlite_master m, pragma_index_list(m.name) l \
             WHERE m.type = 'table' AND l.origin = 'c' AND l.\"unique\" = 1",
            [],
            |row| row.get(0),
        )
        .expect("count");
    assert_eq!(usize::try_from(created), Ok(UNIQUE_INDEXES.len()));
}

#[test]
fn later_tables_do_not_exist_yet() {
    let conn = migrated();
    for table in LATER_TABLES {
        let found = strings(
            &conn,
            "SELECT name FROM sqlite_master WHERE name = ?1",
            table,
        );
        assert!(found.is_empty(), "{table} belongs to a later version");
    }
}

#[test]
fn columns_match_the_description() {
    let conn = migrated();
    for (table, _, expected) in EXPECTED_TABLES {
        let expected: Vec<_> = expected
            .iter()
            .map(|&(name, kind, not_null, default, pk)| {
                (
                    name.to_owned(),
                    kind.to_owned(),
                    not_null,
                    default.map(str::to_owned),
                    pk,
                )
            })
            .collect();
        assert_eq!(columns(&conn, table), expected, "columns of {table}");
    }
}

#[test]
fn table_options_match_the_description() {
    let conn = migrated();
    for (table, without_rowid, _) in EXPECTED_TABLES {
        let (wr, strict): (bool, bool) = conn
            .query_row(
                "SELECT wr, strict FROM pragma_table_list WHERE schema = 'main' AND name = ?1",
                [table],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .expect("table listed");
        assert_eq!(wr, without_rowid, "WITHOUT ROWID of {table}");
        assert!(!strict, "{table} is not declared STRICT");
    }
}

#[test]
fn indexes_match_the_description() {
    let conn = migrated();
    for (name, table, unique, condition, expected_columns) in EXPECTED_INDEXES {
        let partial = condition.is_some();
        let flags: (bool, bool) = conn
            .query_row(
                "SELECT \"unique\", partial FROM pragma_index_list(?1) WHERE name = ?2",
                [table, name],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap_or_else(|_| panic!("index {name} on {table}"));
        assert_eq!(flags, (unique, partial), "{name}");
        assert_eq!(
            index_condition(&conn, name).as_deref(),
            condition,
            "condition of {name}"
        );
        let mut stmt = conn
            .prepare(
                "SELECT name, \"desc\" FROM pragma_index_xinfo(?1) WHERE key = 1 ORDER BY seqno",
            )
            .expect("prepare");
        let found: Vec<(String, bool)> = stmt
            .query_map([name], |row| Ok((row.get(0)?, row.get(1)?)))
            .expect("query")
            .collect::<Result<_, _>>()
            .expect("rows");
        let expected: Vec<(String, bool)> = expected_columns
            .iter()
            .map(|&(column, desc)| (column.to_owned(), desc))
            .collect();
        assert_eq!(found, expected, "columns of {name}");
    }
}

/// The `WHERE` condition of an index as written in the schema, spaces collapsed.
fn index_condition(conn: &Connection, name: &str) -> Option<String> {
    let sql: String = conn
        .query_row(
            "SELECT sql FROM sqlite_master WHERE type = 'index' AND name = ?1",
            [name],
            |row| row.get(0),
        )
        .expect("index");
    let (_, condition) = sql.split_once(" WHERE ")?;
    Some(condition.split_whitespace().collect::<Vec<_>>().join(" "))
}

#[test]
fn index_keys_compare_bytes() {
    let conn = migrated();
    for table in TABLES {
        for index in strings(&conn, "SELECT name FROM pragma_index_list(?1)", table) {
            let collations = strings(
                &conn,
                "SELECT coll FROM pragma_index_xinfo(?1) WHERE key = 1",
                &index,
            );
            assert!(
                collations.iter().all(|coll| coll == "BINARY"),
                "{index}: {collations:?}"
            );
        }
    }
    // Paths and model names that differ only in case or a slash are different.
    conn.execute_batch(
        "INSERT INTO projects (cwd, display_name) VALUES ('/p', 'a'), ('/P', 'b'), ('/p/', 'c');
         INSERT INTO models (raw_name) VALUES ('m'), ('M'), ('m ');
         INSERT INTO sources (root_path, origin, added_at)
              VALUES ('/r', 'user', 0), ('/R', 'user', 0);",
    )
    .expect("distinct rows");
}

#[test]
fn unique_constraints_match_the_description() {
    let conn = migrated();
    let mut found = BTreeSet::new();
    for table in TABLES {
        let mut stmt = conn
            .prepare("SELECT name FROM pragma_index_list(?1) WHERE \"unique\" = 1")
            .expect("prepare");
        let names: Vec<String> = stmt
            .query_map([table], |row| row.get(0))
            .expect("query")
            .collect::<Result<_, _>>()
            .expect("rows");
        for name in names {
            let columns = strings(
                &conn,
                "SELECT name FROM pragma_index_info(?1) ORDER BY seqno",
                &name,
            );
            found.insert((table.to_owned(), columns));
        }
    }
    let expected: BTreeSet<(String, Vec<String>)> = EXPECTED_UNIQUE
        .iter()
        .map(|(table, columns)| {
            (
                (*table).to_owned(),
                columns.iter().map(|&column| column.to_owned()).collect(),
            )
        })
        .collect();
    assert_eq!(found, expected);
}

#[test]
fn foreign_keys_match_the_description() {
    let conn = migrated();
    let mut found = BTreeSet::new();
    for table in TABLES {
        let mut stmt = conn
            .prepare(
                "SELECT \"from\", \"table\", \"to\", on_delete FROM pragma_foreign_key_list(?1)",
            )
            .expect("prepare");
        let keys: Vec<(String, String, String, String)> = stmt
            .query_map([table], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
            })
            .expect("query")
            .collect::<Result<_, _>>()
            .expect("rows");
        for (from, to_table, to, on_delete) in keys {
            found.insert((table.to_owned(), from, to_table, to, on_delete));
        }
    }
    let expected: BTreeSet<_> = EXPECTED_FOREIGN_KEYS
        .into_iter()
        .map(|(table, from, to_table, to, on_delete)| {
            (
                table.to_owned(),
                from.to_owned(),
                to_table.to_owned(),
                to.to_owned(),
                on_delete.to_owned(),
            )
        })
        .collect();
    assert_eq!(found, expected);
}

/// Foreign key columns without an index: `models` rows are never deleted, and an
/// index on the largest table would cost every insert.
const UNINDEXED_FOREIGN_KEYS: [(&str, &str); 1] = [("messages", "model_id")];

/// The plan of a query, one detail line per step.
fn query_plan(conn: &Connection, sql: &str) -> Vec<String> {
    let mut stmt = conn
        .prepare(&format!("EXPLAIN QUERY PLAN {sql}"))
        .expect("prepare");
    // EXPLAIN needs every parameter bound; the value does not matter.
    let unbound = vec![rusqlite::types::Null; stmt.parameter_count()];
    stmt.query_map(rusqlite::params_from_iter(unbound), |row| row.get(3))
        .expect("query")
        .collect::<Result<_, _>>()
        .expect("rows")
}

#[test]
fn deletes_find_the_child_rows_through_an_index() {
    let conn = migrated();
    for (table, column, ..) in EXPECTED_FOREIGN_KEYS {
        // The lookup that a delete or an id change of the parent row runs.
        let plan = query_plan(&conn, &format!("SELECT 1 FROM {table} WHERE {column} = ?1"));
        let searched = plan.iter().any(|step| step.starts_with("SEARCH "));
        let expected = !UNINDEXED_FOREIGN_KEYS.contains(&(table, column));
        assert_eq!(searched, expected, "{table}.{column}: {plan:?}");
    }
}

#[test]
fn the_live_file_condition_is_the_one_of_the_unique_index() {
    let conn = migrated();
    let sql: String = conn
        .query_row(
            "SELECT sql FROM sqlite_master WHERE name = 'files_live'",
            [],
            |row| row.get(0),
        )
        .expect("index");
    assert!(
        sql.ends_with(&format!(" WHERE {LIVE_FILE_CONDITION}")),
        "{sql}"
    );
    assert_eq!(LIVE_FILE_CONDITION, "status <> 'superseded'");
}

#[test]
fn a_lookup_by_path_finds_the_live_row_through_the_unique_index() {
    let conn = migrated();
    let source = insert_source(&conn);
    for status in ["superseded", "superseded", "gone"] {
        insert_file(&conn, source, "a.jsonl", "main", status).expect("generation");
    }
    let lookup = format!("SELECT id, status FROM files WHERE {LIVE_FILE_BY_PATH}");
    assert_eq!(
        query_plan(&conn, &lookup),
        ["SEARCH files USING INDEX files_live (source_id=? AND rel_path=?)"]
    );
    let live: (i64, String) = conn
        .query_row(&lookup, params![source, "a.jsonl"], |row| {
            Ok((row.get(0)?, row.get(1)?))
        })
        .expect("one live row");
    assert_eq!(live, (3, "gone".to_owned()));
}

#[test]
fn an_upsert_names_the_live_file_condition_in_its_target() {
    let conn = migrated();
    let source = insert_source(&conn);
    insert_file(&conn, source, "a.jsonl", "main", "superseded").expect("old generation");
    insert_file(&conn, source, "a.jsonl", "main", "gone").expect("live row");
    let upsert = format!(
        "INSERT INTO files (source_id, rel_path, kind) VALUES (?1, ?2, 'main') \
         ON CONFLICT {LIVE_FILE_CONFLICT_TARGET} DO UPDATE SET status = 'pending'"
    );
    for path in ["a.jsonl", "b.jsonl"] {
        conn.execute(&upsert, params![source, path])
            .expect("upsert");
    }
    let mut stmt = conn
        .prepare("SELECT id, rel_path, status FROM files ORDER BY id")
        .expect("prepare");
    let rows: Vec<(i64, String, String)> = stmt
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
        .expect("query")
        .collect::<Result<_, _>>()
        .expect("rows");
    let expected = [
        (1, "a.jsonl", "superseded"),
        (2, "a.jsonl", "pending"),
        (3, "b.jsonl", "pending"),
    ]
    .map(|(id, path, status)| (id, path.to_owned(), status.to_owned()));
    assert_eq!(rows, expected);
    // Without the condition the statement does not even prepare.
    let bare = "INSERT INTO files (source_id, rel_path, kind) VALUES (1, 'c', 'main') \
                ON CONFLICT (source_id, rel_path) DO NOTHING";
    assert!(conn.prepare(bare).is_err());
}

#[test]
fn auto_vacuum_is_incremental() {
    let conn = migrated();
    let mode: i64 = conn
        .query_row("PRAGMA auto_vacuum", [], |row| row.get(0))
        .expect("pragma");
    // 0 none, 1 full, 2 incremental.
    assert_eq!(mode, 2);
}

fn constraint(result: rusqlite::Result<usize>) -> i32 {
    let error = result.expect_err("the constraint must fail");
    assert_eq!(
        error.sqlite_error_code(),
        Some(ErrorCode::ConstraintViolation)
    );
    error.sqlite_error().expect("sqlite error").extended_code
}

const CHECK: i32 = rusqlite::ffi::SQLITE_CONSTRAINT_CHECK;
const FOREIGN_KEY: i32 = rusqlite::ffi::SQLITE_CONSTRAINT_FOREIGNKEY;
const UNIQUE: i32 = rusqlite::ffi::SQLITE_CONSTRAINT_UNIQUE;

const FILE_KINDS: [&str; 4] = ["main", "agent", "workflow", "backup_copy"];
const FILE_STATUSES: [&str; 5] = ["ok", "pending", "partial", "gone", "superseded"];
/// Values of the older draft that the schema must refuse.
const OLD_FILE_KINDS: [&str; 3] = ["session", "subagent", "other"];
const OLD_FILE_STATUSES: [&str; 2] = ["indexing", "error"];

fn insert_source(conn: &Connection) -> i64 {
    conn.execute(
        "INSERT INTO sources (root_path, origin, added_at) VALUES ('/r', 'default', 0)",
        [],
    )
    .expect("source");
    conn.last_insert_rowid()
}

fn insert_file(
    conn: &Connection,
    source: i64,
    path: &str,
    kind: &str,
    status: &str,
) -> rusqlite::Result<usize> {
    conn.execute(
        "INSERT INTO files (source_id, rel_path, kind, status) VALUES (?1, ?2, ?3, ?4)",
        params![source, path, kind, status],
    )
}

#[test]
fn file_kind_and_status_take_exactly_the_listed_values() {
    let conn = migrated();
    let source = insert_source(&conn);
    for (n, kind) in FILE_KINDS.iter().enumerate() {
        for status in FILE_STATUSES {
            insert_file(&conn, source, &format!("{n}-{status}"), kind, status).expect("valid row");
        }
    }
    for kind in OLD_FILE_KINDS {
        assert_eq!(
            constraint(insert_file(&conn, source, "x", kind, "ok")),
            CHECK,
            "{kind}"
        );
    }
    for status in OLD_FILE_STATUSES {
        assert_eq!(
            constraint(insert_file(&conn, source, "x", "main", status)),
            CHECK,
            "{status}"
        );
    }
    let default: String = {
        conn.execute(
            "INSERT INTO files (source_id, rel_path, kind) VALUES (?1, 'default', 'main')",
            [source],
        )
        .expect("default status");
        conn.query_row(
            "SELECT status FROM files WHERE rel_path = 'default'",
            [],
            |row| row.get(0),
        )
        .expect("row")
    };
    assert_eq!(default, "pending");
}

#[test]
fn only_superseded_rows_share_a_path() {
    let conn = migrated();
    let source = insert_source(&conn);
    insert_file(&conn, source, "a.jsonl", "main", "superseded").expect("old generation");
    insert_file(&conn, source, "a.jsonl", "main", "superseded").expect("older generation");
    insert_file(&conn, source, "a.jsonl", "main", "ok").expect("live generation");
    for status in ["ok", "pending", "partial", "gone"] {
        let result = insert_file(&conn, source, "a.jsonl", "main", status);
        assert_eq!(
            constraint(result),
            UNIQUE,
            "second live row with status {status}"
        );
    }
    // A gone row blocks a new row for the same path; it is revived instead.
    insert_file(&conn, source, "b.jsonl", "main", "gone").expect("gone row");
    assert_eq!(
        constraint(insert_file(&conn, source, "b.jsonl", "main", "pending")),
        UNIQUE
    );
}

fn insert_parse_error(
    conn: &Connection,
    values: (&str, &str, Option<&str>),
) -> rusqlite::Result<usize> {
    conn.execute(
        "INSERT INTO parse_errors (file_id, byte_offset, category, line, column, code, version) \
         VALUES (1, (SELECT count(*) FROM parse_errors), ?1, 1, 1, ?2, ?3)",
        params![values.0, values.1, values.2],
    )
}

fn serialized<T: serde::Serialize>(value: T) -> String {
    serde_json::to_value(value)
        .expect("serializable")
        .as_str()
        .expect("string")
        .to_owned()
}

#[test]
fn parse_errors_take_only_codes_and_a_version() {
    let conn = migrated();
    let source = insert_source(&conn);
    insert_file(&conn, source, "a.jsonl", "main", "ok").expect("file");
    let categories = [
        IssueCategory::Io,
        IssueCategory::Syntax,
        IssueCategory::Data,
        IssueCategory::Eof,
    ];
    let codes = [
        IssueCode::ReadFailed,
        IssueCode::InvalidJson,
        IssueCode::UnexpectedValue,
        IssueCode::TruncatedLine,
    ];
    for category in categories {
        for code in codes {
            assert_eq!(serialized(code), code.as_str());
            let row = (serialized(category), serialized(code));
            insert_parse_error(&conn, (&row.0, &row.1, Some("2.1.311"))).expect("valid row");
        }
    }
    insert_parse_error(&conn, ("data", "invalid_json", None)).expect("no version");
    let text = "message: invalid type: string \"secret\"";
    for bad in [
        (text, "invalid_json", None),
        ("data", text, None),
        ("data", "invalid_json", Some(text)),
        ("data", "invalid_json", Some("")),
        ("data", "invalid_json", Some(&*"9".repeat(65))),
        ("data", "invalid_json", Some("2.1 beta")),
        ("data", "invalid_json", Some("2.1/311")),
    ] {
        assert_eq!(constraint(insert_parse_error(&conn, bad)), CHECK, "{bad:?}");
    }
}

/// Most bytes of a format version in `parse_errors`.
const VERSION_BYTES: usize = 64;

/// The ASCII characters that a format version may hold.
fn is_version_character(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'+' | b'-')
}

#[test]
fn a_version_takes_exactly_its_ascii_characters() {
    let conn = migrated();
    let source = insert_source(&conn);
    insert_file(&conn, source, "a.jsonl", "main", "ok").expect("file");
    for byte in 0..=0x7f_u8 {
        let version = format!("2{}1", char::from(byte));
        let result = insert_parse_error(&conn, ("data", "invalid_json", Some(&version)));
        if is_version_character(byte) {
            result.unwrap_or_else(|error| panic!("{byte:#04x}: {error}"));
        } else {
            assert_eq!(constraint(result), CHECK, "{byte:#04x}");
        }
    }
    let longest = "9".repeat(VERSION_BYTES);
    insert_parse_error(&conn, ("data", "invalid_json", Some(&longest))).expect("64 bytes");
    // GLOB and length() stop at a NUL byte; the text behind it must not get in.
    for version in [
        "\0".to_owned(),
        "2.1\0message: invalid type: string \"secret\"".to_owned(),
        format!("{longest}\0"),
        "\u{e9}".to_owned(),
    ] {
        assert_eq!(
            constraint(insert_parse_error(
                &conn,
                ("data", "invalid_json", Some(&version))
            )),
            CHECK,
            "{version:?}"
        );
    }
    // A version is text: the bytes of a valid one as a BLOB are refused, and a number
    // becomes text through the type of the column.
    let insert = "INSERT INTO parse_errors (file_id, byte_offset, category, line, column, code, \
                  version) VALUES (1, ?1, 'data', 1, 1, 'invalid_json', ?2)";
    let blob = conn.execute(insert, params![1000, b"2.1".to_vec()]);
    assert_eq!(constraint(blob), CHECK);
    conn.execute(insert, params![1001, 21]).expect("number");
    let stored: String = conn
        .query_row(
            "SELECT typeof(version) FROM parse_errors WHERE byte_offset = 1001",
            [],
            |row| row.get(0),
        )
        .expect("row");
    assert_eq!(stored, "text");
}

/// `(table, column, every value the CHECK allows, one value it refuses, an insert
/// that takes the value as ?1)`. The inserts need the rows of [`block_fixture`].
type CheckedSet = (
    &'static str,
    &'static str,
    &'static [&'static str],
    &'static str,
    &'static str,
);

const CHECKED_SETS: [CheckedSet; 9] = [
    (
        "sources",
        "origin",
        &["default", "xdg_legacy", "env", "user"],
        "network",
        "INSERT INTO sources (root_path, origin, added_at) VALUES ('/check', ?1, 0)",
    ),
    (
        "files",
        "kind",
        &["main", "agent", "workflow", "backup_copy"],
        "subagent",
        "INSERT INTO files (source_id, rel_path, kind) VALUES (1, 'check', ?1)",
    ),
    (
        "files",
        "status",
        &["ok", "pending", "partial", "gone", "superseded"],
        "error",
        "INSERT INTO files (source_id, rel_path, kind, status) VALUES (1, 'check', 'main', ?1)",
    ),
    (
        "parse_errors",
        "category",
        &["io", "syntax", "data", "eof"],
        "unknown",
        "INSERT INTO parse_errors (file_id, byte_offset, category, line, column, code)
              VALUES (1, 99, ?1, 1, 1, 'invalid_json')",
    ),
    (
        "parse_errors",
        "code",
        &[
            "read_failed",
            "invalid_json",
            "unexpected_value",
            "truncated_line",
        ],
        "invalid_type",
        "INSERT INTO parse_errors (file_id, byte_offset, category, line, column, code)
              VALUES (1, 99, 'data', 1, 1, ?1)",
    ),
    (
        "sessions",
        "title_source",
        &["custom", "ai", "agent_name", "first_prompt", "none"],
        "guess",
        "INSERT INTO sessions (session_uuid, title_source) VALUES ('check', ?1)",
    ),
    (
        "sessions",
        "cost_status",
        &["ok", "partial", "unpriced", "none"],
        "free",
        "INSERT INTO sessions (session_uuid, cost_status) VALUES ('check', ?1)",
    ),
    (
        "content_blocks",
        "kind",
        &[
            "text",
            "tool_use",
            "tool_result",
            "thinking",
            "redacted_thinking",
            "image",
            "document",
            "title",
            "other",
        ],
        "audio",
        "INSERT INTO content_blocks (message_id, block_index, kind, session_id)
              VALUES (1, 99, ?1, 1)",
    ),
    (
        "content_blocks",
        "fts_state",
        &["0", "1", "2"],
        "3",
        "INSERT INTO content_blocks (message_id, block_index, kind, session_id, fts_state)
              VALUES (1, 99, 'text', 1, ?1)",
    ),
];

/// The value list of `CHECK (<column> IN (…))` in the definition of `table`.
fn check_values(conn: &Connection, table: &str, column: &str) -> BTreeSet<String> {
    let sql: String = conn
        .query_row(
            "SELECT sql FROM sqlite_master WHERE type = 'table' AND name = ?1",
            [table],
            |row| row.get(0),
        )
        .expect("table");
    let opening = format!("CHECK ({column} IN (");
    let start = sql.find(&opening).expect("value check") + opening.len();
    let end = start + sql[start..].find(')').expect("end of the list");
    sql[start..end]
        .split(',')
        .map(|value| value.trim().trim_matches('\'').to_owned())
        .collect()
}

#[test]
fn every_value_check_takes_exactly_its_set() {
    let conn = migrated();
    block_fixture(&conn);
    for (table, column, allowed, refused, insert) in CHECKED_SETS {
        let listed: BTreeSet<String> = allowed.iter().map(|&value| value.to_owned()).collect();
        assert_eq!(
            check_values(&conn, table, column),
            listed,
            "{table}.{column}"
        );
        for value in allowed.iter().chain([&refused]) {
            // Each value on its own, rolled back afterwards.
            let tx = conn.unchecked_transaction().expect("transaction");
            let result = tx.execute(insert, [value]);
            if value == &refused {
                assert_eq!(constraint(result), CHECK, "{table}.{column} = {value}");
            } else {
                result.unwrap_or_else(|error| panic!("{table}.{column} = {value}: {error}"));
            }
        }
    }
    // No value check of the schema is left out of the list above.
    let checks: i64 = conn
        .query_row(
            "SELECT sum((length(sql) - length(replace(sql, ' IN (', ''))) / length(' IN ('))
               FROM sqlite_master WHERE type = 'table'",
            [],
            |row| row.get(0),
        )
        .expect("count");
    assert_eq!(checks, i64::try_from(CHECKED_SETS.len()).expect("small"));
}

fn block_fixture(conn: &Connection) {
    let source = insert_source(conn);
    insert_file(conn, source, "a.jsonl", "main", "ok").expect("file");
    conn.execute_batch(
        "INSERT INTO sessions (id, session_uuid) VALUES (1, 's');
         INSERT INTO messages (id, session_id, file_id, line_no, byte_offset, byte_len, type)
              VALUES (1, 1, 1, 1, 0, 10, 'user');",
    )
    .expect("session and message");
}

#[test]
fn content_block_kinds_states_and_document_ids_are_guarded() {
    let conn = migrated();
    block_fixture(&conn);
    let insert = |index: i64, kind: &str, state: i64, doc: Option<i64>| {
        conn.execute(
            "INSERT INTO content_blocks (message_id, block_index, kind, session_id, fts_state, doc_id)
             VALUES (1, ?1, ?2, 1, ?3, ?4)",
            params![index, kind, state, doc],
        )
    };
    let kinds = [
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
    for (index, kind) in (0..).zip(kinds) {
        insert(index, kind, 0, None).expect("listed kind");
    }
    assert_eq!(constraint(insert(100, "audio", 0, None)), CHECK);
    assert_eq!(constraint(insert(101, "text", 3, None)), CHECK);
    insert(102, "text", 1, Some(7)).expect("first use of a document id");
    assert_eq!(constraint(insert(103, "text", 1, Some(7))), UNIQUE);
}

#[test]
fn foreign_keys_are_enforced() {
    let conn = migrated();
    let refused = [
        "INSERT INTO files (source_id, rel_path, kind) VALUES (99, 'a', 'main')",
        "INSERT INTO parse_errors (file_id, byte_offset, category, line, column, code)
              VALUES (99, 0, 'data', 1, 1, 'invalid_json')",
        "INSERT INTO messages (session_id, file_id, line_no, byte_offset, byte_len, type)
              VALUES (99, 99, 1, 0, 1, 'user')",
        "INSERT INTO content_blocks (message_id, block_index, kind, session_id)
              VALUES (99, 0, 'text', 1)",
        "INSERT INTO sessions (session_uuid, project_id) VALUES ('s', 99)",
    ];
    for sql in refused {
        assert_eq!(constraint(conn.execute(sql, [])), FOREIGN_KEY, "{sql}");
    }
}

#[test]
fn deleting_a_source_removes_its_rows() {
    let conn = migrated();
    block_fixture(&conn);
    conn.execute(
        "INSERT INTO content_blocks (message_id, block_index, kind, session_id) VALUES (1, 0, 'text', 1)",
        [],
    )
    .expect("block");
    conn.execute("DELETE FROM sources", []).expect("delete");
    for table in ["files", "messages", "content_blocks"] {
        let left: i64 = conn
            .query_row(&format!("SELECT count(*) FROM {table}"), [], |row| {
                row.get(0)
            })
            .expect("count");
        assert_eq!(left, 0, "{table}");
    }
    let file: Option<i64> = conn
        .query_row("SELECT file_id FROM sessions", [], |row| row.get(0))
        .expect("session kept");
    assert_eq!(file, None);
}

/// Statements that a migration script must not contain: the framework owns the
/// transaction and the connection settings.
const FORBIDDEN_IN_SCRIPTS: [&str; 9] = [
    "BEGIN",
    "COMMIT",
    "END",
    "ROLLBACK",
    "SAVEPOINT",
    "RELEASE",
    "VACUUM",
    "PRAGMA",
    "ATTACH",
];

#[test]
fn migration_scripts_leave_the_transaction_alone() {
    for step in MIGRATIONS {
        let code: String = step
            .sql
            .lines()
            .map(|line| line.split_once("--").map_or(line, |(code, _)| code))
            .collect::<Vec<_>>()
            .join("\n");
        let words: BTreeSet<String> = code
            .split(|c: char| !c.is_ascii_alphanumeric() && c != '_')
            .map(str::to_ascii_uppercase)
            .collect();
        for word in FORBIDDEN_IN_SCRIPTS {
            assert!(!words.contains(word), "version {}: {word}", step.version);
        }
    }
}

#[test]
fn migration_list_has_consecutive_versions_from_one() {
    for (expected, step) in (1..).zip(MIGRATIONS) {
        assert_eq!(step.version, expected);
    }
    assert_eq!(SCHEMA_VERSION, 1);
}

#[test]
fn sqlite_versions_parse_strictly() {
    let cases = [
        ("3.45.0", Some((3, 45, 0))),
        ("3.54.1", Some((3, 54, 1))),
        ("10.0.12", Some((10, 0, 12))),
        ("3.45", None),
        ("3.45.0.1", None),
        ("3.45.+1", None),
        (" 3.45.0", None),
        ("3..0", None),
        ("", None),
        ("v3.45.0", None),
    ];
    for (text, expected) in cases {
        let parsed = SqliteVersion::parse(text).map(|v| (v.major, v.minor, v.patch));
        assert_eq!(parsed, expected, "{text:?}");
    }
}

#[test]
fn the_minimum_sqlite_version_is_the_boundary() {
    let supported = |text| SqliteVersion::parse(text).expect("version").is_supported();
    assert_eq!(MIN_SQLITE_VERSION.to_string(), "3.45.0");
    assert!(supported("3.45.0"));
    assert!(supported("3.45.1"));
    assert!(supported("3.46.0"));
    assert!(supported("4.0.0"));
    assert!(!supported("3.44.99"));
    assert!(!supported("3.44.0"));
    assert!(!supported("2.99.99"));
}
