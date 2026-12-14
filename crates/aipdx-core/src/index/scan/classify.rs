//! What to read of each discovered transcript, decided by comparing what its listing
//! saw with the live row the index keeps for its path. Nothing here writes the index.

use std::cmp::{Ordering, Reverse};
use std::collections::{BTreeMap, HashMap};
use std::fmt;
use std::path::PathBuf;

use rusqlite::types::{FromSql, FromSqlError, FromSqlResult, ValueRef};
use rusqlite::{Connection, Row};

use super::discover::REL_PATH_SEPARATOR;
use super::{
    AppendReader, DiscoveredFile, Discovery, DiscoveryCounts, ListingState, Observed, ReadError,
    ResumePoint, RewriteReason, ScanError, ScanRoot, SourceDiscovery, Start, discover,
};
use crate::index::schema::live_file_condition;
use crate::safefs::{SafeFs, SourceKind};

#[cfg(test)]
mod tests;

/// The live rows of the main transcripts of one source; `?1` is the source id. The
/// condition of the live rows is the one of the schema word for word, so that SQLite
/// can use the indexes on `(source_id, rel_path)`.
const LIVE_ROWS_SQL: &str = concat!(
    "SELECT id, rel_path, size, mtime_ns, file_key, head_hash, indexed_offset, ",
    "indexed_lines, anchor_hash, status FROM files ",
    "WHERE source_id = ?1 AND kind = 'main' AND ",
    live_file_condition!()
);

/// A transcript to read in this pass, and where to start.
pub struct FileJob {
    /// Number of the source of the root in the index.
    pub source_id: i64,
    /// Row of the file in the index; `None` for a transcript the index holds no row
    /// for yet.
    pub file_id: Option<i64>,
    /// Path below the root, with `/` between the parts: the key of the row.
    pub rel_path: String,
    /// Path to open through the gate.
    pub path: PathBuf,
    /// What the listing saw of the file.
    pub observed: Observed,
    /// Where reading starts.
    pub start: Start,
    /// The row is marked gone and the file is back under its path.
    pub revive: bool,
}

impl FileJob {
    /// Opens the transcript through the gate and stands at the start of the job, as
    /// [`AppendReader::open`] does with the path and the key the listing saw.
    ///
    /// # Errors
    /// Those of [`AppendReader::open`]; only [`ReadError::Gone`] tells that the file
    /// no longer exists.
    pub fn open(&self, gate: &SafeFs) -> Result<AppendReader, ReadError> {
        AppendReader::open(gate, &self.path, self.observed.key, self.start)
    }

    /// Bytes from the start of the job to the size the listing saw, for progress. The
    /// reader reads up to the size at opening, which may be larger by then.
    pub const fn bytes_to_read(&self) -> u64 {
        let offset = match self.start {
            Start::Beginning => 0,
            Start::Resume(point) => point.offset,
        };
        self.observed.len.saturating_sub(offset)
    }
}

/// Prints neither path: the names of project directories and sessions are private.
impl fmt::Debug for FileJob {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FileJob")
            .field("source_id", &self.source_id)
            .field("file_id", &self.file_id)
            .field("observed", &self.observed)
            .field("start", &self.start)
            .field("revive", &self.revive)
            .finish_non_exhaustive()
    }
}

/// How many transcripts a pass leaves alone, and why.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ScanCounts {
    /// Transcripts left alone as read to their end: status `ok`, offset and stored
    /// size equal to the listed size, a line count that is not negative, a known
    /// listed modification time equal to the stored one, and a stored key, if any,
    /// equal to the listed one.
    pub unchanged: u64,
    /// Transcripts not read, by [`RewriteReason`]: `KeyChanged`, `Shrunk`,
    /// `MissingAnchor` or `InvalidState`. A reason not in the map counted none.
    pub rewritten: BTreeMap<RewriteReason, u64>,
    /// Rows found gone: the length of [`ScanPlan::gone`].
    pub gone: u64,
    /// What the listings held besides the main session transcripts, and how many
    /// directories were not listed whole, over all roots. Which unseen directories
    /// these counts leave out is told at [`DiscoveryCounts::unlisted_project_dirs`].
    pub discovery: DiscoveryCounts,
}

/// What a pass reads.
#[derive(Debug, Default)]
pub struct ScanPlan {
    /// The transcripts to read, newest first: by modification time, latest first,
    /// then in the order of the roots, then by relative path in byte order; those
    /// without a known modification time come last.
    pub jobs: Vec<FileJob>,
    /// Rows of transcripts no longer found, in ascending order, to be marked gone.
    /// A row already marked gone is not listed again.
    pub gone: Vec<i64>,
    /// Rows marked gone whose file is listed again under their path but not read in
    /// this pass, being counted in [`ScanCounts::rewritten`], in ascending order. They
    /// are given so that the writer can set them back to waiting to be read
    /// (`pending`), as their file is there; nothing here writes them. A row marked
    /// gone that is read is not here but in [`Self::jobs`], with [`FileJob::revive`].
    pub revive_unread: Vec<i64>,
    /// How many transcripts are left alone, and why.
    pub counts: ScanCounts,
}

/// Compares what the discovery found with the live rows of the main transcripts of
/// each source, read with one query per source. A transcript without a row is read
/// from the start. Of the others, one counted in [`ScanCounts::unchanged`] is left
/// alone, then one counted in [`ScanCounts::rewritten`] is not read; any other is
/// read from the start when nothing of it was read, else on from where indexing
/// stopped, where the reader checks that the bytes before that point are still the
/// ones read. A row marked gone whose file is found again is revived by its job or
/// listed in [`ScanPlan::revive_unread`]. A row whose file the discovery did not
/// find is gone only where the rule of [`SourceDiscovery`] says so. Writes nothing.
/// The discovery must hold each source once, as it does for roots with distinct
/// source numbers; the caller sees to it. Nothing else may write the index between
/// the discovery and this call: a row stored in between for a transcript created after
/// its directory was listed would be listed as gone, although its file is there.
///
/// # Errors
/// [`ScanError::Database`] when the index cannot be read, also when a row holds a
/// value of another type than its column, which stops the whole pass.
pub fn classify(conn: &Connection, discovery: &Discovery) -> Result<ScanPlan, ScanError> {
    let mut plan = ScanPlan::default();
    let mut jobs = Vec::new();
    for (root_order, source) in discovery.sources.iter().enumerate() {
        let mut rows = live_rows(conn, source.source_id)?;
        plan.counts.discovery.add_counts(&source.counts);
        for file in &source.files {
            let row = rows.remove(&file.rel_path);
            match job_for(source.source_id, file, row.as_ref(), &mut plan.counts) {
                Some(job) => jobs.push((root_order, job)),
                None => plan.revive_unread.extend(
                    row.filter(|row| row.status == FileStatus::Gone)
                        .map(|row| row.id),
                ),
            }
        }
        let gone = rows.into_values().filter(|row| is_gone(source, row));
        plan.gone.extend(gone.map(|row| row.id));
    }
    jobs.sort_by(newest_first);
    plan.jobs = jobs.into_iter().map(|(_, job)| job).collect();
    plan.gone.sort_unstable();
    plan.revive_unread.sort_unstable();
    plan.counts.gone = u64::try_from(plan.gone.len()).unwrap_or(u64::MAX);
    Ok(plan)
}

/// Discovers the transcripts of the roots, which must have distinct source numbers,
/// and classifies them: [`discover()`], then [`classify()`]. Writes nothing.
///
/// # Errors
/// Those of [`discover()`] and [`classify()`].
pub fn plan(gate: &SafeFs, conn: &Connection, roots: &[ScanRoot]) -> Result<ScanPlan, ScanError> {
    classify(conn, &discover(gate, roots)?)
}

/// The row of `files` that the index keeps for a transcript path.
#[cfg_attr(test, derive(Clone, Debug, PartialEq, Eq))]
pub(crate) struct FileRow {
    pub(crate) id: i64,
    pub(crate) rel_path: String,
    /// Size and modification time when the file was last read to its end.
    pub(crate) size: Option<i64>,
    pub(crate) mtime_ns: Option<i64>,
    /// Identity as `device:inode` text.
    pub(crate) file_key: Option<String>,
    pub(crate) head_hash: Option<i64>,
    pub(crate) indexed_offset: i64,
    pub(crate) indexed_lines: i64,
    pub(crate) anchor_hash: Option<i64>,
    pub(crate) status: FileStatus,
}

/// State of a live row: every one but `superseded`, which the query leaves out.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FileStatus {
    /// Read to its end.
    Ok,
    /// Not read yet.
    Pending,
    /// Read part of the way.
    Partial,
    /// Not found by an earlier pass.
    Gone,
}

/// What to do with a discovered transcript.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Decision {
    /// No row: read it from the start into a new row.
    New,
    /// Read to its end and not changed since: leave it alone.
    Unchanged,
    /// Read on from where indexing stopped, once the reader checked the bytes before.
    Resume { from: ResumePoint, revive: bool },
    /// Nothing of it was read: read it from the start into its row.
    Beginning { revive: bool },
    /// Its row cannot be read on: count it and do not read it.
    Rewritten(RewriteReason),
}

/// Decides what to do with a discovered transcript from what its listing saw and the
/// live row of its path, checking in this order: no row; a negative offset or line
/// count; another identity than the stored one (see [`RewriteReason::KeyChanged`]
/// for what equal text does not prove); read to its end with the stored size and a
/// known modification time equal to the stored one; shorter than the offset; nothing
/// read yet; no anchor hash; else read on. Looks at no file.
pub(crate) fn decide(observed: &Observed, row: Option<&FileRow>) -> Decision {
    let Some(row) = row else {
        return Decision::New;
    };
    let (Ok(offset), Ok(lines)) = (
        u64::try_from(row.indexed_offset),
        u64::try_from(row.indexed_lines),
    ) else {
        return Decision::Rewritten(RewriteReason::InvalidState);
    };
    if row
        .file_key
        .as_ref()
        .is_some_and(|key| *key != observed.key.to_string())
    {
        return Decision::Rewritten(RewriteReason::KeyChanged);
    }
    if row.read_whole(observed, offset) {
        return Decision::Unchanged;
    }
    if observed.len < offset {
        return Decision::Rewritten(RewriteReason::Shrunk);
    }
    let revive = row.status == FileStatus::Gone;
    if offset == 0 {
        return Decision::Beginning { revive };
    }
    let Some(anchor_hash) = row.anchor_hash else {
        return Decision::Rewritten(RewriteReason::MissingAnchor);
    };
    let from = ResumePoint {
        offset,
        lines,
        anchor_hash: Some(anchor_hash),
        head_hash: row.head_hash,
    };
    Decision::Resume { from, revive }
}

impl FileRow {
    fn from_row(row: &Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self {
            id: row.get(0)?,
            rel_path: row.get(1)?,
            size: row.get(2)?,
            mtime_ns: row.get(3)?,
            file_key: row.get(4)?,
            head_hash: row.get(5)?,
            indexed_offset: row.get(6)?,
            indexed_lines: row.get(7)?,
            anchor_hash: row.get(8)?,
            status: row.get(9)?,
        })
    }

    /// Tells whether the file was read to its end, `offset`, and still has the size
    /// and the known modification time stored then.
    fn read_whole(&self, observed: &Observed, offset: u64) -> bool {
        self.status == FileStatus::Ok
            && self.size.and_then(|size| u64::try_from(size).ok()) == Some(observed.len)
            && observed.modified_ns.is_some()
            && self.mtime_ns == observed.modified_ns
            && offset == observed.len
    }
}

impl FromSql for FileStatus {
    fn column_result(value: ValueRef<'_>) -> FromSqlResult<Self> {
        match value.as_str()? {
            "ok" => Ok(Self::Ok),
            "pending" => Ok(Self::Pending),
            "partial" => Ok(Self::Partial),
            "gone" => Ok(Self::Gone),
            _ => Err(FromSqlError::InvalidType),
        }
    }
}

/// The live rows of the main transcripts of a source, by path.
fn live_rows(conn: &Connection, source_id: i64) -> Result<HashMap<String, FileRow>, ScanError> {
    let mut statement = conn.prepare_cached(LIVE_ROWS_SQL)?;
    let rows = statement
        .query_map([source_id], FileRow::from_row)?
        .map(|row| row.map(|row| (row.rel_path.clone(), row)))
        .collect::<rusqlite::Result<_>>()?;
    Ok(rows)
}

/// The job of a discovered transcript, or none when it is left alone, which is
/// counted.
fn job_for(
    source_id: i64,
    file: &DiscoveredFile,
    row: Option<&FileRow>,
    counts: &mut ScanCounts,
) -> Option<FileJob> {
    let (start, revive) = match decide(&file.observed, row) {
        Decision::New => (Start::Beginning, false),
        Decision::Beginning { revive } => (Start::Beginning, revive),
        Decision::Resume { from, revive } => (Start::Resume(from), revive),
        Decision::Unchanged => {
            counts.unchanged += 1;
            return None;
        }
        Decision::Rewritten(reason) => {
            *counts.rewritten.entry(reason).or_default() += 1;
            return None;
        }
    };
    Some(FileJob {
        source_id,
        file_id: row.map(|row| row.id),
        rel_path: file.rel_path.clone(),
        path: file.path.clone(),
        observed: file.observed,
        start,
        revive,
    })
}

/// Order of jobs, each with the place of its root: that of [`ScanPlan::jobs`].
fn newest_first(left: &(usize, FileJob), right: &(usize, FileJob)) -> Ordering {
    Reverse(left.1.observed.modified_ns)
        .cmp(&Reverse(right.1.observed.modified_ns))
        .then(left.0.cmp(&right.0))
        .then_with(|| left.1.rel_path.cmp(&right.1.rel_path))
}

/// Tells whether a row that the discovery of its source did not find is gone, by the
/// rule of [`SourceDiscovery`]. A row already marked gone, and one whose path is not
/// that of a file directly in a project directory, are not listed.
fn is_gone(source: &SourceDiscovery, row: &FileRow) -> bool {
    if row.status == FileStatus::Gone {
        return false;
    }
    let Some(slug) = project_dir_of(&row.rel_path) else {
        return false;
    };
    let named = |slugs: &[String]| slugs.iter().any(|named| named == slug);
    if named(&source.unlisted_slugs) {
        return false;
    }
    named(&source.seen_slugs) || source.state == ListingState::Complete
}

/// The project directory of a path below a root that names a file directly in a
/// project directory of the transcript directory.
fn project_dir_of(rel_path: &str) -> Option<&str> {
    let (dir, rest) = rel_path.split_once(REL_PATH_SEPARATOR)?;
    let (slug, name) = rest.split_once(REL_PATH_SEPARATOR)?;
    (dir == SourceKind::Transcript.dir() && !name.contains(REL_PATH_SEPARATOR)).then_some(slug)
}
