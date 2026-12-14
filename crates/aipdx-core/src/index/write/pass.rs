//! One indexing pass over the transcript roots: the roots become sources of the index,
//! the scan plans what to read, the rows of transcripts no longer found are marked
//! gone and those found again set back to pending, and the planned transcripts are
//! read, newest first, until the pass is cancelled.
//!
//! Every write is a transaction of its own and none spans two transcripts, so a pass
//! that stops, cancelled or on an error, keeps what it committed, and the next pass
//! reads on from there. A rewritten transcript is counted and its rows are kept as
//! they were; no row is marked superseded.

use std::sync::atomic::{AtomicBool, Ordering};

use rusqlite::Connection;

use super::batch::{
    BatchLimits, Committed, FileEnd, FileWrite, Flow, PassWrite, index_file, unix_now_ms,
};
use super::error::WriteError;
use super::gone::{Marked, mark_files};
use super::report::{PassProgress, PassReport};
use super::sources::{register_sources, stamp_scan};
use crate::index::scan::{AcceptedRoot, FileJob, ReadError, ScanPlan, plan};
use crate::safefs::SafeFs;

#[cfg(test)]
mod tests;

/// Writes the index in passes over the transcript roots, on the caller's thread. It
/// may move to another thread with the writer connection it holds.
///
/// The gate is built by the caller from the real paths of the roots it gives, and the
/// indexer holds it for its whole life, while the roots are given again to each
/// [`Self::run`]. Keeping the gate and the roots in step is for the caller to do.
pub struct Indexer<'a> {
    /// The writer connection of the index.
    conn: &'a mut Connection,
    /// The gate every transcript is opened through.
    gate: &'a SafeFs,
    /// When the transaction of a batch commits.
    limits: BatchLimits,
    /// Now, in Unix milliseconds.
    clock: fn() -> i64,
}

impl<'a> Indexer<'a> {
    /// An indexer that writes through `conn`, the writer connection of the index
    /// ([`crate::index::db::IndexWriter::connection`]), and opens transcripts through
    /// `gate`, built from the real paths of the roots that each pass is given.
    pub fn new(conn: &'a mut Connection, gate: &'a SafeFs) -> Self {
        Self::with(conn, gate, BatchLimits::DEFAULT, unix_now_ms)
    }

    /// An indexer whose transactions commit at `limits` and that reads the time from
    /// `clock`.
    const fn with(
        conn: &'a mut Connection,
        gate: &'a SafeFs,
        limits: BatchLimits,
        clock: fn() -> i64,
    ) -> Self {
        Self {
            conn,
            gate,
            limits,
            clock,
        }
    }

    /// Runs one pass over `roots`, resolved for this pass: adds them to the sources of
    /// the index, plans the pass, marks the rows of transcripts no longer found gone
    /// and sets those found again back to pending, then reads the planned transcripts
    /// in the order of the plan, newest first. Once every transcript is done with, it
    /// stamps the end of the scan on each source of the pass.
    ///
    /// `cancel` is looked at before planning, before each transcript and after each
    /// commit. A cancelled pass returns its report with
    /// [`PassReport::cancelled`] set and stamps no source: a transcript stopped
    /// mid-way stays partly read, those not started are left as they were, and the
    /// next pass reads on from there. `progress` is told how far the pass has got
    /// after planning, after each commit and after each transcript it is done with,
    /// with no transaction open; a panic of it leaves the commits as they are.
    ///
    /// A transcript that cannot be read on counts in the report and does not stop
    /// the pass; only one gone when opened is marked gone. Nothing marks a row
    /// superseded: a rewritten transcript keeps its rows as they were.
    ///
    /// What a pass does not see counts in the report only as a number of its plan
    /// counts: a transcript directory that cannot be listed whole, with the project
    /// directories it leaves out unnamed, in
    /// [`unlisted_transcript_dirs`](crate::index::scan::DiscoveryCounts::unlisted_transcript_dirs);
    /// a project directory it named that cannot be listed whole in
    /// [`unlisted_project_dirs`](crate::index::scan::DiscoveryCounts::unlisted_project_dirs);
    /// a project directory whose name is not valid UTF-8 only in
    /// [`non_utf8`](crate::index::scan::DiscoveryCounts::non_utf8). A transcript
    /// directory that is a link whose target is missing, or that was removed after its
    /// root was accepted, cannot be listed; one the root did not hold when it was
    /// accepted counts nowhere. The scan of the source is stamped all the same, and no
    /// row below a directory not listed whole is marked gone. The rows of a source whose root is not given to the pass are
    /// not looked at, so none of them is marked gone either.
    ///
    /// Transcripts are read newest first: where the transcripts of one session in two
    /// roots both give it a generated title and neither a custom one, the session
    /// keeps that of the older one, written last.
    ///
    /// A transcript moved to another project directory is read into a new row, while
    /// its session keeps the old row as its file and, once that row is marked gone,
    /// stays flagged gone until the old path is found again. A transcript whose last
    /// line is not finished is opened and committed again on every pass, since what
    /// was read of it never reaches its length.
    ///
    /// # Errors
    /// [`WriteError::Unsupported`] where transcripts cannot be told apart;
    /// [`WriteError::Database`] when the index refused a statement or a commit. The
    /// pass stops then, without its report; what it committed stays, and no source
    /// is stamped.
    pub fn run(
        &mut self,
        roots: Vec<AcceptedRoot>,
        cancel: &AtomicBool,
        progress: &mut dyn FnMut(&PassProgress),
    ) -> Result<PassReport, WriteError> {
        debug_assert!(self.conn.is_autocommit(), "a transaction is open already");
        let mut caller = Caller { cancel, progress };
        let registered = register_sources(self.conn, roots, (self.clock)())?;
        let mut report = PassReport {
            roots_left_out: registered.left_out,
            ..PassReport::default()
        };
        if caller.cancelled() {
            report.cancelled = true;
            return Ok(report);
        }
        let plan = plan(self.gate, self.conn, &registered.roots)?;
        report.add_plan(&plan.counts);
        self.read_plan(&plan, &mut report, &mut caller)?;
        if !report.cancelled {
            let sources = registered.roots.iter().map(|root| root.source_id);
            stamp_scan(self.conn, sources, (self.clock)())?;
        }
        Ok(report)
    }

    /// Marks the rows of `plan` gone and back, then tries its jobs in their order
    /// until one is stopped or the caller cancels, counting each in `report`.
    fn read_plan(
        &mut self,
        plan: &ScanPlan,
        report: &mut PassReport,
        caller: &mut Caller<'_>,
    ) -> Result<(), WriteError> {
        let mut done = PassProgress {
            files_total: count(plan.jobs.len()),
            bytes_total: plan.jobs.iter().map(FileJob::bytes_to_read).sum(),
            ..PassProgress::default()
        };
        (caller.progress)(&done);
        report.add_marked(mark_files(self.conn, &plan.gone, &plan.revive_unread)?);
        let mut pass = PassWrite::new(self.limits, self.clock);
        for job in &plan.jobs {
            if caller.cancelled() {
                report.cancelled = true;
                return Ok(());
            }
            let bad_lines_before = report.bad_lines;
            let end = self.try_job(job, &mut pass, report, (caller, &done))?;
            if end == Some(FileEnd::Stopped) {
                report.cancelled = true;
                return Ok(());
            }
            done.files_done += 1;
            done.bytes_done += job.bytes_to_read();
            done.bad_lines += report.bad_lines - bad_lines_before;
            (caller.progress)(&done);
        }
        Ok(())
    }

    /// Opens the transcript of `job` and writes it, counting the outcome in `report`;
    /// returns how its write ended, `None` when it was not written. A row marked gone
    /// whose transcript is there again is set back to pending before anything is
    /// read, even when it cannot be opened; one whose transcript is gone when opened
    /// is marked gone. The caller is told the progress past `done` after each commit.
    fn try_job(
        &mut self,
        job: &FileJob,
        pass: &mut PassWrite,
        report: &mut PassReport,
        (caller, done): (&mut Caller<'_>, &PassProgress),
    ) -> Result<Option<FileEnd>, WriteError> {
        let Some(file) = FileWrite::main(job.source_id, &job.rel_path) else {
            // The discovery hands out main transcripts only.
            report.files.refused += 1;
            return Ok(None);
        };
        let opened = job.open(self.gate);
        if let (true, Some(file_id)) = (job.revive, job.file_id)
            && !matches!(opened, Err(ReadError::Gone))
        {
            report.add_marked(mark_files(self.conn, &[], &[file_id])?);
        }
        let mut reader = match opened {
            Ok(reader) => reader,
            Err(error) => {
                self.not_opened(job, error, report)?;
                return Ok(None);
            }
        };
        let planned = job.bytes_to_read();
        let written = index_file(self.conn, &mut reader, &file, pass, &mut |committed| {
            (caller.progress)(&during(done, committed, planned));
            if caller.cancelled() {
                Flow::Stop
            } else {
                Flow::Continue
            }
        })?;
        debug_assert!(
            job.file_id.is_none() || written.file_id.is_none_or(|id| job.file_id == Some(id)),
            "the write went to another row than the one planned"
        );
        report.add_file(&written);
        Ok(Some(written.end))
    }

    /// Counts a transcript that could not be opened, after marking its row gone when
    /// it is gone and has a row: the one count of that row.
    fn not_opened(
        &mut self,
        job: &FileJob,
        error: ReadError,
        report: &mut PassReport,
    ) -> Result<(), WriteError> {
        let marked = match (error, job.file_id) {
            (ReadError::Gone, Some(file_id)) => mark_files(self.conn, &[file_id], &[])?,
            _ => Marked::default(),
        };
        report.add_open_error(error, marked.gone > 0);
        Ok(())
    }
}

/// What the caller of a pass gave it to be stopped and told how far it has got.
struct Caller<'c> {
    cancel: &'c AtomicBool,
    progress: &'c mut dyn FnMut(&PassProgress),
}

impl Caller<'_> {
    /// Whether the caller asked the pass to stop.
    fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }
}

/// How far the pass has got while the write of a transcript whose planned bytes are
/// `planned` has committed `committed`, the transcripts before it being `done`. The
/// bytes of a transcript that grew since it was listed count up to those planned, so
/// the bytes done never pass those planned.
fn during(done: &PassProgress, committed: &Committed, planned: u64) -> PassProgress {
    PassProgress {
        bytes_done: done.bytes_done + committed.bytes_read.min(planned),
        bad_lines: done.bad_lines + committed.bad_lines,
        ..*done
    }
}

/// A count of jobs as a number of the report.
fn count(jobs: usize) -> u64 {
    u64::try_from(jobs).unwrap_or(u64::MAX)
}
