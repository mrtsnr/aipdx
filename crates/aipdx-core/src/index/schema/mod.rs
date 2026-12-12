//! Schema of the index database: the versioned DDL scripts, the SQLite version they
//! need and the stored text format of tool input.
//!
//! Every schema version is one SQL script in this directory. The migration framework
//! in [`crate::index::migrate`] applies the scripts in order and records the version
//! reached in the `meta` table under [`META_SCHEMA_VERSION_KEY`].

use std::fmt;

mod tool_use;

pub use tool_use::{
    EDIT_FIELD_LIMIT, EDIT_FIELDS, EDIT_LIST_FIELD, FIELD_SEPARATOR, FlattenedToolInput,
    KNOWN_TOOLS, NAME_SEPARATOR, NESTING_LIMIT, TOOL_INPUT_FIELDS, TOOL_INPUT_LIMIT,
    TRUNCATION_MARKER, flatten_tool_input,
};

/// One step of the schema history: the script that turns the previous version into
/// `version`.
#[derive(Clone, Copy, Debug)]
pub struct Migration {
    /// Schema version that the script produces; versions start at 1 and have no gaps.
    pub version: u32,
    /// DDL statements of the step, run inside the migration transaction with foreign
    /// key enforcement off. A table that `ALTER TABLE` cannot change is rebuilt the
    /// way SQLite documents it (create the new table, copy the rows, drop the old
    /// table, rename the new one, create its indexes again) and its child rows stay.
    /// No `ON DELETE` action runs inside a step, so a step that removes rows removes
    /// their children itself; every foreign key is checked before the commit. The
    /// script controls no transaction and sets no pragma.
    pub sql: &'static str,
}

/// Every schema version in order; the last one is the current schema.
pub const MIGRATIONS: &[Migration] = &[Migration {
    version: 1,
    sql: include_str!("v1.sql"),
}];

/// Schema version that this build creates and reads.
pub const SCHEMA_VERSION: u32 = MIGRATIONS[MIGRATIONS.len() - 1].version;

// The framework applies the steps in list order and records each version, so the
// list must count up from 1 without gaps; the build fails otherwise.
const _: () = {
    let mut index = 0;
    let mut expected = 1;
    while index < MIGRATIONS.len() {
        assert!(
            MIGRATIONS[index].version == expected,
            "schema versions count up from 1"
        );
        index += 1;
        expected += 1;
    }
};

/// Table that holds the schema version and the other database settings.
pub const META_TABLE: &str = "meta";

/// Key of the `meta` row that holds the schema version.
pub const META_SCHEMA_VERSION_KEY: &str = "schema_version";

/// Tables of the current schema, for maintenance that runs table by table.
pub const TABLES: [&str; 9] = [
    META_TABLE,
    "sources",
    "files",
    "parse_errors",
    "projects",
    "models",
    "sessions",
    "messages",
    "content_blocks",
];

/// Unique index that keeps one live row per path in `files`.
pub const FILES_LIVE_INDEX: &str = "files_live";

/// Unique index that keeps one block per search document id in `content_blocks`.
pub const CONTENT_BLOCKS_DOC_INDEX: &str = "content_blocks_doc";

/// Named indexes of the current schema.
pub const INDEXES: [&str; 18] = [
    FILES_LIVE_INDEX,
    "files_not_ok",
    "files_path",
    "files_session",
    "sessions_recent",
    "sessions_project_recent",
    "sessions_parent",
    "sessions_file",
    "sessions_project",
    "sessions_copy_of",
    "messages_session_order",
    "messages_usage_key",
    "messages_uuid",
    "messages_api_msg",
    CONTENT_BLOCKS_DOC_INDEX,
    "content_blocks_pending",
    "content_blocks_tool",
    "content_blocks_dup",
];

/// A unique index of the schema as SQLite reports it: without it, or with another
/// definition under its name, a database takes rows that the schema refuses.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct UniqueIndex {
    /// Name of the index.
    pub name: &'static str,
    /// Table that the index belongs to.
    pub table: &'static str,
    /// Indexed columns in order, each compared with [`INDEX_KEY_COLLATION`].
    pub columns: &'static [&'static str],
    /// Whether the index has a `WHERE` condition; the condition itself is stored
    /// only as schema text and is not compared.
    pub partial: bool,
}

/// Collation of the key columns of the unique indexes: keys compare byte by byte, so
/// two paths that differ only in letter case are two keys.
pub const INDEX_KEY_COLLATION: &str = "BINARY";

/// The named unique indexes of the current schema, with the definition that a
/// database at the current version must have.
pub const UNIQUE_INDEXES: [UniqueIndex; 2] = [
    UniqueIndex {
        name: FILES_LIVE_INDEX,
        table: "files",
        columns: &["source_id", "rel_path"],
        partial: true,
    },
    UniqueIndex {
        name: CONTENT_BLOCKS_DOC_INDEX,
        table: "content_blocks",
        columns: &["doc_id"],
        partial: true,
    },
];

/// Views of the current schema.
pub const VIEWS: [&str; 0] = [];

/// Triggers of the current schema.
pub const TRIGGERS: [&str; 0] = [];

/// Kind of a schema object, as the `type` column of `sqlite_master` names it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ObjectKind {
    /// A table, `WITHOUT ROWID` and virtual tables included.
    Table,
    /// An index created by name; the automatic indexes of `UNIQUE` and `PRIMARY KEY`
    /// constraints are not listed.
    Index,
    /// A view.
    View,
    /// A trigger.
    Trigger,
}

impl ObjectKind {
    /// The `sqlite_master.type` value of the kind.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Table => "table",
            Self::Index => "index",
            Self::View => "view",
            Self::Trigger => "trigger",
        }
    }
}

/// Named objects of one kind.
pub type ObjectGroup = (ObjectKind, &'static [&'static str]);

/// Every named object of the current schema, by kind. A database at the current
/// version that lacks one of them, has an object of another kind under its name, or
/// has a table, index, view or trigger that is not listed here (aside from what
/// SQLite creates on its own: `sqlite_sequence`, the `sqlite_stat` tables and the
/// automatic indexes of constraints) is not an index database; a version that adds a
/// virtual table lists its shadow tables as well. Names and kinds are compared, and the
/// indexes of [`UNIQUE_INDEXES`] by what SQLite reports of them, not the stored
/// schema text, so a changed column, `CHECK` or index condition goes unnoticed:
/// comparing that text would tie the check to the way each SQLite release writes and
/// rewrites it.
pub const SCHEMA_OBJECTS: [ObjectGroup; 4] = [
    (ObjectKind::Table, &TABLES),
    (ObjectKind::Index, &INDEXES),
    (ObjectKind::View, &VIEWS),
    (ObjectKind::Trigger, &TRIGGERS),
];

/// Writes the condition of the live rows of `files`, so that the constants below
/// and the queries of the crate can be put together at compile time.
macro_rules! live_file_condition {
    () => {
        "status <> 'superseded'"
    };
}
pub(crate) use live_file_condition;

/// Condition that keeps the live row of each path in `files`: every row except the
/// superseded generations, `gone` rows included. It is the condition of the partial
/// unique index `files_live`, and SQLite matches a partial index only with a query
/// that repeats its condition word for word; a lookup by path without it (or with
/// `status = 'ok'`) may return superseded generations and cannot rely on the
/// uniqueness. Queries take the condition from here or use [`LIVE_FILE_BY_PATH`].
pub const LIVE_FILE_CONDITION: &str = live_file_condition!();

/// `WHERE` clause that finds the live row of a path: `?1` is the source id, `?2`
/// the path relative to the source root.
pub const LIVE_FILE_BY_PATH: &str = concat!(
    "source_id = ?1 AND rel_path = ?2 AND ",
    live_file_condition!()
);

/// Conflict target of an upsert into `files`:
/// `INSERT INTO files (…) VALUES (…) ON CONFLICT <target> DO UPDATE SET …`. SQLite
/// refuses the statement when the target leaves out the condition, because no
/// unique constraint covers `(source_id, rel_path)` alone.
pub const LIVE_FILE_CONFLICT_TARGET: &str =
    concat!("(source_id, rel_path) WHERE ", live_file_condition!());

/// Value of `PRAGMA auto_vacuum` set before the first table is created: free pages
/// are kept until an explicit `incremental_vacuum` returns them to the file system.
pub const AUTO_VACUUM_INCREMENTAL: i64 = 2;

/// Oldest SQLite release that runs the schema: the search table needs
/// `contentless_delete` (3.43.0) and the trigram option `remove_diacritics` (3.45.0).
pub const MIN_SQLITE_VERSION: SqliteVersion = SqliteVersion {
    major: 3,
    minor: 45,
    patch: 0,
};

/// A SQLite release number as reported by `sqlite_version()`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SqliteVersion {
    /// Major version.
    pub major: u32,
    /// Minor version.
    pub minor: u32,
    /// Patch version.
    pub patch: u32,
}

impl SqliteVersion {
    /// Reads a `major.minor.patch` version. Anything else, including a fourth part or
    /// a sign, gives `None`.
    pub fn parse(text: &str) -> Option<Self> {
        let mut parts = text.split('.').map(parse_number);
        let version = Self {
            major: parts.next()??,
            minor: parts.next()??,
            patch: parts.next()??,
        };
        parts.next().is_none().then_some(version)
    }

    /// Tells whether the schema runs on this release.
    pub fn is_supported(self) -> bool {
        self >= MIN_SQLITE_VERSION
    }
}

impl fmt::Display for SqliteVersion {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}.{}", self.major, self.minor, self.patch)
    }
}

/// Reads a decimal number made of ASCII digits only (no sign, no spaces).
pub(crate) fn parse_number(text: &str) -> Option<u32> {
    if text.is_empty() || !text.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    text.parse().ok()
}

#[cfg(test)]
mod tests;
