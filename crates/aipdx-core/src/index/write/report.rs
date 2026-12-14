//! What became of the transcripts of an indexing pass, in numbers.
//!
//! A pass adds up here what its plan left alone, what the write of each transcript it
//! read committed and why it read nothing of the others. How many directories the
//! pass could not list whole comes with the counts of its plan, so that a pass that
//! found nothing because it could not look tells so. The reports hold numbers
//! only: no path, no SQL text and no transcript text, so they are safe to log.

#[cfg(test)]
mod tests;

use super::batch::{FileEnd, FileReport};
use super::gone::Marked;
use super::lines::LineCounts;
use crate::index::scan::{ReadError, RewriteReason, ScanCounts};
use crate::safefs::SafeFsError;
use crate::transcript::ParseCounters;

/// How far a pass has got, as its caller is told while it runs.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PassProgress {
    /// Planned transcripts done with, whether read or not.
    pub files_done: u64,
    /// Transcripts the pass planned to read.
    pub files_total: u64,
    /// Bytes of the planned reading done with.
    pub bytes_done: u64,
    /// Bytes the pass planned to read.
    pub bytes_total: u64,
    /// Lines committed so far that could not be parsed or read.
    pub bad_lines: u64,
}

/// Transcripts not read on from where indexing stopped because they were rewritten,
/// by [`RewriteReason`]: those the plan of the pass left alone and those found
/// rewritten when opened.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RewriteCounts {
    /// Another file under the path: [`RewriteReason::KeyChanged`].
    pub key_changed: u64,
    /// Shorter than what was read: [`RewriteReason::Shrunk`].
    pub shrunk: u64,
    /// No anchor hash kept: [`RewriteReason::MissingAnchor`].
    pub missing_anchor: u64,
    /// The bytes before the resume point changed: [`RewriteReason::AnchorMismatch`].
    pub anchor_mismatch: u64,
    /// The first bytes changed: [`RewriteReason::HeadMismatch`].
    pub head_mismatch: u64,
    /// A reading state that no pass writes: [`RewriteReason::InvalidState`].
    pub invalid_state: u64,
}

impl RewriteCounts {
    /// The counter of the transcripts rewritten for `reason`.
    fn counter(&mut self, reason: RewriteReason) -> &mut u64 {
        match reason {
            RewriteReason::KeyChanged => &mut self.key_changed,
            RewriteReason::Shrunk => &mut self.shrunk,
            RewriteReason::MissingAnchor => &mut self.missing_anchor,
            RewriteReason::AnchorMismatch => &mut self.anchor_mismatch,
            RewriteReason::HeadMismatch => &mut self.head_mismatch,
            RewriteReason::InvalidState => &mut self.invalid_state,
        }
    }
}

/// What became of the transcripts of a pass. A transcript that the pass tried to
/// open counts once, by how its write ended or why it was not opened; those that the
/// plan left alone as rewritten, and the rows marked gone or back, count besides. No
/// count but [`Self::marked_gone`] and [`Self::vanished_before_reading`] is of
/// transcripts gone.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FileCounts {
    /// Read up to their length at opening.
    pub read_to_end: u64,
    /// Left partly read when the write was stopped after a commit; the next pass
    /// reads on from there.
    pub left_partial: u64,
    /// Reading failed, when opened or after; what was committed before stays.
    pub read_failed: u64,
    /// A position did not fit an index integer; the commits before it stay.
    pub out_of_range: u64,
    /// Rows marked gone: their transcript is no longer listed, or was gone when
    /// opened.
    pub marked_gone: u64,
    /// Rows marked gone set back to pending, as their transcript is there again.
    pub revived: u64,
    /// Transcripts gone when opened without a row that this marked gone: one without
    /// a row, or whose row was marked gone already.
    pub vanished_before_reading: u64,
    /// Not read on because they were rewritten, by reason.
    pub rewritten: RewriteCounts,
    /// Another file than the one listed when opened, or changed while opened.
    pub changed: u64,
    /// Refused by the file gate for another reason than their size, or not written
    /// as their path is not one of a main transcript, which the discovery never hands
    /// out.
    pub refused: u64,
    /// Refused by the file gate as larger than its limit.
    pub too_large: u64,
    /// Not opened: the platform offers no way to open files safely yet.
    pub unsupported: u64,
}

impl FileCounts {
    /// Counts how the write of a transcript ended.
    fn add_end(&mut self, end: FileEnd) {
        let counter = match end {
            FileEnd::ReadToEnd => &mut self.read_to_end,
            FileEnd::Stopped => &mut self.left_partial,
            // A reader fails with an input or output error only once it is open.
            FileEnd::ReadFailed(_) => &mut self.read_failed,
            FileEnd::OutOfRange => &mut self.out_of_range,
        };
        *counter += 1;
    }

    /// Counts a transcript that could not be opened; `marked_gone` tells whether its
    /// row was marked gone for it.
    fn add_open_error(&mut self, error: ReadError, marked_gone: bool) {
        let counter = match error {
            ReadError::Gone if marked_gone => &mut self.marked_gone,
            ReadError::Gone => &mut self.vanished_before_reading,
            ReadError::Changed => &mut self.changed,
            ReadError::Rewritten(reason) => self.rewritten.counter(reason),
            ReadError::Unsupported => &mut self.unsupported,
            ReadError::Refused(refusal) => self.refusal(refusal),
            ReadError::Io(_) => &mut self.read_failed,
        };
        *counter += 1;
    }

    /// The counter of a refusal of the file gate. A refusal is never `gone`, even one
    /// that says the file was not found.
    fn refusal(&mut self, refusal: SafeFsError) -> &mut u64 {
        match refusal {
            SafeFsError::TooLarge => &mut self.too_large,
            SafeFsError::InvalidPath
            | SafeFsError::NonUtf8Path
            | SafeFsError::PathTooLong
            | SafeFsError::NotAllowed
            | SafeFsError::Denied
            | SafeFsError::NotFound
            | SafeFsError::PermissionDenied
            | SafeFsError::SymlinkLoop
            | SafeFsError::NotRegularFile
            | SafeFsError::MultipleLinks
            | SafeFsError::Changed
            | SafeFsError::Unsupported
            | SafeFsError::InvalidContext
            | SafeFsError::Io(_) => &mut self.refused,
        }
    }
}

/// What an indexing pass did, in numbers. The counts of lines, rows and bytes are
/// those committed; the parser counts are reported but not stored in the index.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PassReport {
    /// What the plan of the pass left alone, what the listings held, and how many
    /// directories they did not list whole; all zero when the pass was cancelled
    /// before it planned. A root that held no transcript directory when it was
    /// accepted counts in neither of the two counts of directories not listed whole; a
    /// transcript directory that is a link whose target is missing, or that was removed
    /// after its root was accepted, counts as one not listed. The two counts at zero
    /// do not on their own tell that the pass saw every main session transcript: what
    /// else to look at is told at
    /// [`unlisted_project_dirs`](crate::index::scan::DiscoveryCounts::unlisted_project_dirs).
    /// A transcript seen is not one read either; what became of each counts in
    /// [`Self::files`].
    pub plan: ScanCounts,
    /// What became of the transcripts.
    pub files: FileCounts,
    /// What the committed lines held, list items skipped included.
    pub lines: ParseCounters,
    /// Message rows added.
    pub messages: u64,
    /// Content block rows added.
    pub blocks: u64,
    /// Lines that could not be parsed or read: the lines counted in
    /// [`ParseCounters::issues`] of [`Self::lines`] and the lines skipped for being too
    /// long, [`Self::oversized_lines`]. A line read again counts again.
    pub bad_lines: u64,
    /// Parse error rows added: at most one for each line of [`Self::bad_lines`]. Fewer
    /// when the file of a line holds the most parse error rows it keeps already, or
    /// when the place of the line in its file holds one already, as for a line read
    /// again.
    pub parse_errors: u64,
    /// Lines skipped for being too long; each counts in [`Self::bad_lines`] as well.
    pub oversized_lines: u64,
    /// Records whose time is text that is not a time.
    pub unparsed_times: u64,
    /// Bytes read past where reading started, skipped lines included.
    pub bytes_read: u64,
    /// Lines read, skipped lines included.
    pub lines_read: u64,
    /// Transactions committed by the writes of the transcripts.
    pub commits: u64,
    /// Roots left out of the pass: one whose real path is not text, or a root given
    /// twice.
    pub roots_left_out: u64,
    /// Whether the pass was cancelled before its end.
    pub cancelled: bool,
}

impl PassReport {
    /// Keeps the counts of the plan of the pass, its only one, and adds the
    /// transcripts that the plan left alone as rewritten to [`FileCounts::rewritten`].
    /// Called once per pass. A second call keeps its own plan counts in place of the
    /// first ones, but adds its rewritten transcripts to those already counted, the
    /// first plan's included.
    pub(super) fn add_plan(&mut self, counts: &ScanCounts) {
        for (&reason, &count) in &counts.rewritten {
            *self.files.rewritten.counter(reason) += count;
        }
        self.plan = counts.clone();
    }

    /// Adds what the write of a transcript committed, and how it ended. A write
    /// stopped after a commit counts as left partly read; it does not mark the pass
    /// cancelled, which is for the caller to do.
    pub(super) fn add_file(&mut self, report: &FileReport) {
        let FileReport {
            // Which row took the numbers does not add up over transcripts.
            file_id: _,
            end,
            commits,
            bytes_read,
            lines_read,
            rows,
            parsed,
            oversized_lines,
            unparsed_times,
        } = report;
        let LineCounts {
            messages,
            blocks,
            bad_lines,
            issues_kept,
        } = *rows;
        self.messages += messages;
        self.blocks += blocks;
        self.bad_lines += bad_lines;
        self.parse_errors += issues_kept;
        self.commits += commits;
        self.bytes_read += bytes_read;
        self.lines_read += lines_read;
        self.oversized_lines += oversized_lines;
        self.unparsed_times += unparsed_times;
        self.lines.add_counts(parsed);
        self.files.add_end(*end);
    }

    /// Counts the rows that a marking changed: those marked gone as their transcript
    /// is no longer listed, and those set back to pending as it is there again. A
    /// transcript gone when opened counts through [`Self::add_open_error`] instead,
    /// so that its row counts once.
    pub(super) fn add_marked(&mut self, marked: Marked) {
        let Marked { gone, back } = marked;
        self.files.marked_gone += gone;
        self.files.revived += back;
    }

    /// Counts a transcript that could not be opened: gone, if `marked_gone` tells
    /// that its row was marked gone for it, and otherwise vanished before it was read;
    /// every other error counts by its kind, none of them as gone.
    pub(super) fn add_open_error(&mut self, error: ReadError, marked_gone: bool) {
        self.files.add_open_error(error, marked_gone);
    }
}
