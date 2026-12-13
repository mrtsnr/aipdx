//! The transcript roots of a pass as sources of the index, and the end of a scan of
//! them.
//!
//! A source is kept under the real path of its root. The origin and the time of a
//! source stay those of the pass that added it; the end of the last scan is written
//! only when the caller stamps it.

use rusqlite::{Connection, TransactionBehavior, params};

use super::error::WriteError;
use crate::index::scan::{AcceptedRoot, RootOrigin, ScanRoot};

/// Adds the source of a real root path, or finds it, and returns its id. The update
/// on a conflict writes back the root path the row has, so no value changes, though
/// SQLite counts the row as changed; it is there so that the row is returned, and it
/// leaves the origin and the time of a source added before as they are.
const SOURCE_ROW_SQL: &str = "INSERT INTO sources (root_path, origin, added_at) \
     VALUES (?1, ?2, ?3) ON CONFLICT (root_path) DO UPDATE SET root_path = excluded.root_path \
     RETURNING id";
/// Writes when the last scan of a source ended.
const SCAN_END_SQL: &str = "UPDATE sources SET last_scan_at = ?2 WHERE id = ?1";
/// `origin` of the default root in the home directory.
const ORIGIN_DEFAULT: &str = "default";
/// `origin` of the root that the configuration directory variable names.
const ORIGIN_ENV: &str = "env";
/// `origin` of the root that older versions used in the home directory.
const ORIGIN_XDG_LEGACY: &str = "xdg_legacy";

/// The roots of a pass as sources: each under its number in the index.
pub(super) struct Registered {
    /// The roots kept, in the order given, each source once.
    pub(super) roots: Vec<ScanRoot>,
    /// Roots left out: one whose real path is not text, or one whose source an earlier
    /// root of the pass has already.
    pub(super) left_out: u64,
}

/// Adds each root to `sources` under its real path, or finds it there, in one
/// `IMMEDIATE` transaction. `now` is the time of a source added; a source added before
/// keeps its origin and time. A root whose real path is not text, or whose source an
/// earlier root has, is left out and counted, so the roots kept have distinct source
/// numbers.
///
/// # Errors
/// [`WriteError::Database`] when the database refused a statement or the commit;
/// nothing is added then.
pub(super) fn register_sources(
    conn: &mut Connection,
    roots: Vec<AcceptedRoot>,
    now: i64,
) -> Result<Registered, WriteError> {
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let mut registered = Registered {
        roots: Vec::with_capacity(roots.len()),
        left_out: 0,
    };
    for root in roots {
        let Some(root_path) = root.real_path().to_str() else {
            registered.left_out += 1;
            continue;
        };
        let source_id = source_id(&tx, root_path, origin_name(root.origin()), now)?;
        if registered
            .roots
            .iter()
            .any(|kept| kept.source_id == source_id)
        {
            registered.left_out += 1;
        } else {
            registered.roots.push(ScanRoot { source_id, root });
        }
    }
    tx.commit()?;
    Ok(registered)
}

/// Stamps `now` as the end of the last scan of each source of `source_ids`, in one
/// `IMMEDIATE` transaction.
///
/// # Errors
/// [`WriteError::Database`] when the database refused a statement or the commit;
/// nothing is stamped then.
pub(super) fn stamp_scan(
    conn: &mut Connection,
    source_ids: impl IntoIterator<Item = i64>,
    now: i64,
) -> Result<(), WriteError> {
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    {
        let mut statement = tx.prepare_cached(SCAN_END_SQL)?;
        for source_id in source_ids {
            statement.execute(params![source_id, now])?;
        }
    }
    tx.commit()?;
    Ok(())
}

/// The name of an origin as `sources.origin` keeps it.
const fn origin_name(origin: RootOrigin) -> &'static str {
    match origin {
        RootOrigin::Default => ORIGIN_DEFAULT,
        RootOrigin::Env => ORIGIN_ENV,
        RootOrigin::XdgLegacy => ORIGIN_XDG_LEGACY,
    }
}

/// The id of the source at `root_path`, added with `origin` and `now` when missing.
fn source_id(conn: &Connection, root_path: &str, origin: &str, now: i64) -> rusqlite::Result<i64> {
    conn.prepare_cached(SOURCE_ROW_SQL)?
        .query_row(params![root_path, origin, now], |row| row.get(0))
}

#[cfg(test)]
mod tests;
