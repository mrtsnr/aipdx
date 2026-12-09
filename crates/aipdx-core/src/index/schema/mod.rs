//! Schema of the index database: the versioned DDL scripts and the SQLite version
//! they need.
//!
//! Every schema version is one SQL script in this directory. The migration framework
//! in [`crate::index::migrate`] applies the scripts in order and records the version
//! reached in the `meta` table under [`META_SCHEMA_VERSION_KEY`].

use std::fmt;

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
