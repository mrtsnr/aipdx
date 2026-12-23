//! `index --stats`: one indexing pass over the given roots into the index of the given
//! data directory, told in counts.
//!
//! The pass runs on the calling thread, straight through the writer of the index, the
//! file gate and the indexer of the core: there is nothing to report progress to and
//! nothing to cancel it. Every line is a name and a count, from the roots, the last
//! progress of the pass, its report and what the index holds afterwards; the names
//! are those of the fields they come from, under a prefix for their group, and hold
//! lowercase letters and `_` only (`non_utf8` is printed as `scan_non_utf_names`). No
//! line holds a path or any text of a transcript.

use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

use aipdx_core::dto::error::{AppError, ErrorKind};
use aipdx_core::index::db::{DbError, IndexDb, IndexWriter};
use aipdx_core::index::query::{QueryError, stored_status};
use aipdx_core::index::scan::{
    DiscoveryCounts, RootCandidate, RootOrigin, RootReport, RootState, ScanCounts,
};
use aipdx_core::index::service::gate::{HomeDirs, PassGate, pass_gate};
use aipdx_core::index::write::{
    FileCounts, Indexer, PassProgress, PassReport, RewriteCounts, WriteError,
};
use aipdx_core::transcript::ParseCounters;

#[cfg(test)]
mod tests;

/// A line of the output: a name and a count.
pub type Line = (&'static str, u64);

/// Content blocks whose stored text is not the whole text, all of them and those of
/// tool calls. Reads every block of the index.
const TRUNCATED_SQL: &str = "SELECT count(*), coalesce(sum(kind = 'tool_use'), 0) \
     FROM content_blocks WHERE truncated <> 0";

/// Exit status when the home directory, the deny list or the gate is not set up.
const SETUP_FAILED: u8 = 3;
/// Exit status when the index database fails.
const INDEX_FAILED: u8 = 4;
/// Exit status when no root was accepted.
const NO_ROOT_ACCEPTED: u8 = 5;

/// Why the command failed, each with an exit status and a fixed identifier and
/// message.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Failure {
    /// No home directory is set, so no deny list can be built.
    NoHome,
    /// The deny list or the gate could not be built, or the platform cannot read
    /// transcripts.
    Setup,
    /// Another program holds the writer lock of the data directory.
    Locked,
    /// The index database failed, of the kind given.
    Index(ErrorKind),
    /// No root was accepted; the counts are printed all the same.
    NoRootAccepted,
}

impl Failure {
    /// The exit status.
    pub const fn code(self) -> u8 {
        match self {
            Self::NoHome | Self::Setup => SETUP_FAILED,
            Self::Locked | Self::Index(_) => INDEX_FAILED,
            Self::NoRootAccepted => NO_ROOT_ACCEPTED,
        }
    }

    /// The identifier, for scripts.
    pub const fn id(self) -> &'static str {
        match self {
            Self::NoHome => "home.missing",
            Self::Setup => "index.setup_failed",
            Self::Locked => "index.locked",
            Self::Index(kind) => kind_id(kind),
            Self::NoRootAccepted => "roots.none_accepted",
        }
    }

    /// The fixed message, for people.
    pub const fn message(self) -> &'static str {
        match self {
            Self::NoHome => "the home directory is not set",
            Self::Setup => ErrorKind::IndexSetupFailed.message(),
            Self::Locked => "another program writes the index in this data directory",
            Self::Index(kind) => kind.message(),
            Self::NoRootAccepted => "no transcript root was accepted",
        }
    }
}

/// What the command printed and how it ended.
pub struct Outcome {
    /// The lines, in their fixed order; none when it failed before the pass.
    pub lines: Vec<Line>,
    /// Why it failed, if it did.
    pub failure: Option<Failure>,
}

/// Indexes `roots` into the index in `data_dir`, with the deny list of `dirs`, and
/// counts what happened. A pass that fails leaves the lines of the roots and of its
/// last progress.
pub fn index_stats(data_dir: &Path, roots: &[PathBuf], dirs: &HomeDirs) -> Outcome {
    let mut lines = Vec::new();
    let failure = run(data_dir, roots, dirs, &mut lines).err();
    Outcome { lines, failure }
}

/// Builds the gate, opens the index and runs the pass.
///
/// The gate comes first, built for the data directory made absolute, so that a home
/// directory, a profile directory or a data directory that the deny list does not take
/// stops the command before the data directory is touched. When the data directory
/// resolves to another path, as through a link, the gate is built again for the
/// resolved one, which the deny list takes. The readers close before the writer, so
/// that the writer, closing last, copies the write-ahead log into the database file
/// and removes it.
fn run(
    data_dir: &Path,
    roots: &[PathBuf],
    dirs: &HomeDirs,
    lines: &mut Vec<Line>,
) -> Result<(), Failure> {
    let candidates: Vec<RootCandidate> =
        roots.iter().map(PathBuf::as_path).map(candidate).collect();
    let given = absolute(data_dir);
    let gate = gate_of(&candidates, dirs, &given)?;
    let mut db = IndexDb::open(data_dir).map_err(open_failure)?;
    let mut writer = db.take_writer().ok_or(Failure::Locked)?;
    let gate = if absolute(db.data_dir()) == given {
        gate
    } else {
        gate_of(&candidates, dirs, db.data_dir())?
    };
    let counted = index_and_count(&db, &mut writer, candidates.len(), gate, lines);
    drop(db);
    counted
}

fn gate_of(
    candidates: &[RootCandidate],
    dirs: &HomeDirs,
    data_dir: &Path,
) -> Result<PassGate, Failure> {
    pass_gate(candidates, dirs, data_dir).map_err(|_| Failure::Setup)
}

fn index_and_count(
    db: &IndexDb,
    writer: &mut IndexWriter,
    given: usize,
    gate: PassGate,
    lines: &mut Vec<Line>,
) -> Result<(), Failure> {
    let PassGate {
        gate,
        roots,
        not_accepted,
    } = gate;
    let accepted = roots.len();
    lines.extend(root_lines(given, accepted, &not_accepted));
    let mut last = PassProgress::default();
    let pass = Indexer::new(writer.connection(), &gate).run(
        roots,
        &AtomicBool::new(false),
        &mut |progress| last = *progress,
    );
    lines.extend(progress_lines(&last));
    let report = pass.map_err(|error| match error {
        WriteError::Unsupported => Failure::Setup,
        WriteError::Database(_) => index_failure(error),
    })?;
    lines.extend(report_lines(&report));
    lines.extend(stored_lines(db)?);
    if accepted == 0 {
        return Err(Failure::NoRootAccepted);
    }
    Ok(())
}

/// A root given on the command line, made absolute when it can be.
fn candidate(path: &Path) -> RootCandidate {
    RootCandidate {
        path: absolute(path),
        origin: RootOrigin::Env,
    }
}

/// The path made absolute from the working directory when it can be, `..` kept.
fn absolute(path: &Path) -> PathBuf {
    std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf())
}

/// The candidates given and what became of them.
fn root_lines(given: usize, accepted: usize, others: &[RootReport]) -> [Line; 7] {
    let (mut missing, mut duplicate, mut denied, mut invalid, mut unavailable) = (0, 0, 0, 0, 0);
    for report in others {
        let counter = match report.state {
            RootState::Accepted(_) => continue,
            RootState::Missing => &mut missing,
            RootState::Duplicate { .. } => &mut duplicate,
            RootState::Denied => &mut denied,
            RootState::Invalid(_) => &mut invalid,
            RootState::Unavailable(_) => &mut unavailable,
        };
        *counter += 1;
    }
    [
        ("roots_given", count(given)),
        ("roots_accepted", count(accepted)),
        ("roots_missing", missing),
        ("roots_duplicate", duplicate),
        ("roots_denied", denied),
        ("roots_invalid", invalid),
        ("roots_unavailable", unavailable),
    ]
}

/// How far the pass got: all of it, unless it failed.
fn progress_lines(progress: &PassProgress) -> [Line; 5] {
    let PassProgress {
        files_done,
        files_total,
        bytes_done,
        bytes_total,
        bad_lines,
    } = *progress;
    [
        ("progress_files_done", files_done),
        ("progress_files_total", files_total),
        ("progress_bytes_done", bytes_done),
        ("progress_bytes_total", bytes_total),
        ("progress_bad_lines", bad_lines),
    ]
}

/// Every count of the report, in the order of its fields.
fn report_lines(report: &PassReport) -> Vec<Line> {
    let PassReport {
        plan,
        files,
        lines,
        messages,
        blocks,
        bad_lines,
        parse_errors,
        oversized_lines,
        unparsed_times,
        bytes_read,
        lines_read,
        commits,
        roots_left_out,
        // Nothing cancels the pass.
        cancelled: _,
    } = report;
    let mut out = scan_lines(plan);
    out.extend(file_lines(files));
    out.extend(parse_lines(lines));
    out.extend([
        ("messages_added", *messages),
        ("blocks_added", *blocks),
        ("bad_lines", *bad_lines),
        ("parse_errors_added", *parse_errors),
        ("oversized_lines", *oversized_lines),
        ("unparsed_times", *unparsed_times),
        ("bytes_read", *bytes_read),
        ("lines_read", *lines_read),
        ("commits", *commits),
        ("roots_left_out", *roots_left_out),
    ]);
    out
}

fn scan_lines(plan: &ScanCounts) -> Vec<Line> {
    let ScanCounts {
        unchanged,
        // Counted again in the rewritten files.
        rewritten: _,
        gone,
        discovery,
    } = plan;
    let DiscoveryCounts {
        side_dirs,
        backup_copies,
        other_files,
        links,
        denied,
        non_utf8,
        vanished,
        unlisted_transcript_dirs,
        unlisted_project_dirs,
    } = *discovery;
    vec![
        ("scan_unchanged", *unchanged),
        ("scan_gone", *gone),
        ("scan_side_dirs", side_dirs),
        ("scan_backup_copies", backup_copies),
        ("scan_other_files", other_files),
        ("scan_links", links),
        ("scan_denied", denied),
        ("scan_non_utf_names", non_utf8),
        ("scan_vanished", vanished),
        ("scan_unlisted_transcript_dirs", unlisted_transcript_dirs),
        ("scan_unlisted_project_dirs", unlisted_project_dirs),
    ]
}

fn file_lines(files: &FileCounts) -> [Line; 17] {
    let FileCounts {
        read_to_end,
        left_partial,
        read_failed,
        out_of_range,
        marked_gone,
        revived,
        vanished_before_reading,
        rewritten,
        changed,
        refused,
        too_large,
        unsupported,
    } = *files;
    let RewriteCounts {
        key_changed,
        shrunk,
        missing_anchor,
        anchor_mismatch,
        head_mismatch,
        invalid_state,
    } = rewritten;
    [
        ("files_read_to_end", read_to_end),
        ("files_left_partial", left_partial),
        ("files_read_failed", read_failed),
        ("files_out_of_range", out_of_range),
        ("files_marked_gone", marked_gone),
        ("files_revived", revived),
        ("files_vanished_before_reading", vanished_before_reading),
        ("files_rewritten_key_changed", key_changed),
        ("files_rewritten_shrunk", shrunk),
        ("files_rewritten_missing_anchor", missing_anchor),
        ("files_rewritten_anchor_mismatch", anchor_mismatch),
        ("files_rewritten_head_mismatch", head_mismatch),
        ("files_rewritten_invalid_state", invalid_state),
        ("files_changed", changed),
        ("files_refused", refused),
        ("files_too_large", too_large),
        ("files_unsupported", unsupported),
    ]
}

fn parse_lines(lines: &ParseCounters) -> [Line; 13] {
    let ParseCounters {
        read,
        unread,
        blank,
        issues,
        unknown_types,
        unknown_fields,
        mismatched_fields,
        unknown_block_types,
        invalid_blocks,
        dropped_blocks,
        dropped_result_items,
        unknown_iteration_types,
        dropped_usage_entries,
    } = *lines;
    [
        ("parsed_read", read),
        ("parsed_unread", unread),
        ("parsed_blank", blank),
        ("parsed_issues", issues),
        ("parsed_unknown_types", unknown_types),
        ("parsed_unknown_fields", unknown_fields),
        ("parsed_mismatched_fields", mismatched_fields),
        ("parsed_unknown_block_types", unknown_block_types),
        ("parsed_invalid_blocks", invalid_blocks),
        ("parsed_dropped_blocks", dropped_blocks),
        ("parsed_dropped_result_items", dropped_result_items),
        ("parsed_unknown_iteration_types", unknown_iteration_types),
        ("parsed_dropped_usage_entries", dropped_usage_entries),
    ]
}

/// What the index holds after the pass, read through one of its readers.
fn stored_lines(db: &IndexDb) -> Result<[Line; 4], Failure> {
    let reader = db.reader_pool().get().map_err(index_failure)?;
    let conn = reader.connection();
    let stored = stored_status(conn).map_err(index_failure)?;
    let (blocks, tool_inputs): (i64, i64) = conn
        .query_row(TRUNCATED_SQL, [], |row| Ok((row.get(0)?, row.get(1)?)))
        .map_err(|error| index_failure(QueryError::from(error)))?;
    let unsigned = |n: i64| u64::try_from(n).map_err(|_| Failure::Index(ErrorKind::Internal));
    Ok([
        ("stored_roots", count(stored.roots.len())),
        ("stored_db_bytes", stored.db_bytes),
        ("stored_truncated_blocks", unsigned(blocks)?),
        ("stored_truncated_tool_inputs", unsigned(tool_inputs)?),
    ])
}

/// Why the index could not be opened. A database that is missing or not ready yet
/// fails an open only while another handle holds the writer lock, as when another run
/// creates the index in the same data directory at the same time.
fn open_failure(error: DbError) -> Failure {
    match error {
        DbError::Missing | DbError::NotReady { .. } => Failure::Locked,
        error => index_failure(error),
    }
}

fn index_failure(error: impl Into<AppError>) -> Failure {
    Failure::Index(error.into().kind)
}

fn count(n: usize) -> u64 {
    u64::try_from(n).unwrap_or(u64::MAX)
}

/// The identifier of a kind, as the frontend gets it.
// No wildcard arm: a new kind fails to compile here until it is named.
const fn kind_id(kind: ErrorKind) -> &'static str {
    match kind {
        ErrorKind::IndexUnavailable => "index.unavailable",
        ErrorKind::IndexMissing => "index.missing",
        ErrorKind::IndexNotReady => "index.not_ready",
        ErrorKind::IndexNewerSchema => "index.newer_schema",
        ErrorKind::IndexUnusable => "index.unusable",
        ErrorKind::IndexBusy => "index.busy",
        ErrorKind::IndexCorrupt => "index.corrupt",
        ErrorKind::IndexFailed => "index.failed",
        ErrorKind::IndexSetupFailed => "index.setup_failed",
        ErrorKind::IndexCrashed => "index.crashed",
        ErrorKind::InvalidCursor => "query.invalid_cursor",
        ErrorKind::InvalidArgument => "query.invalid_argument",
        ErrorKind::NotFound => "query.not_found",
        ErrorKind::Internal => "internal",
    }
}
