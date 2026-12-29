//! The rows that the complete lines of a transcript become, from the pieces that the
//! reader hands out. Nothing here reads a file or writes the database.
//!
//! Every line keeps its place in the file ([`LinePosition`]). A `user` or `assistant`
//! line and a title record become a [`MessageRow`], with the rows of its content
//! blocks; a line that cannot be parsed and a line too long to read become an
//! [`IssueRow`], which holds no text. Other lines are only counted.

use super::blocks::{BlockRow, content_rows, title_block};
use super::time::unix_ms;
use crate::index::hash::xxh3;
use crate::index::scan::{Chunk, Piece};
use crate::issue::{IssueCategory, IssueCode, ParseIssue};
use crate::sensitive::Sensitive;
use crate::transcript::{
    AssistantLine, Checked, Lines, ParseCounters, Record, TitleKind, TitleLine, UserLine,
    parse_line,
};

/// Column of an issue that has no position within its line.
const NO_COLUMN: u64 = 0;
/// Most bytes of a version that `parse_errors.version` takes; its CHECK in
/// `index/schema/v1.sql` sets the length to 1 to 64 bytes.
const MAX_VERSION_BYTES: usize = 64;
/// The characters besides ASCII letters and digits that the same CHECK lets into a
/// version.
const VERSION_PUNCTUATION: &[u8] = b".+-";

/// Where a line is in its file. Its bytes run from its first byte up to its line
/// feed, which they leave out; a carriage return before the line feed and the byte
/// order mark at the start of a file are part of them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct LinePosition {
    /// One-based line number.
    pub(super) line_no: u64,
    /// Offset of the first byte in the file.
    pub(super) byte_offset: u64,
    /// Number of bytes.
    pub(super) byte_len: u64,
    /// The xxh3 hash of the bytes.
    pub(super) line_hash: i64,
}

/// What a line leaves for the database.
pub(super) enum LineRow {
    /// A row of the `messages` table.
    Message(Box<MessageRow>),
    /// A row of the `parse_errors` table.
    Issue(IssueRow),
}

/// A row of the `messages` table, without the session and the file it belongs to.
pub(super) struct MessageRow {
    /// Where the line is.
    pub(super) position: LinePosition,
    /// Id of the record in the conversation tree.
    pub(super) uuid: Option<String>,
    /// Id of the parent record.
    pub(super) parent_uuid: Option<String>,
    /// Whether the record is part of a subagent's side chain; only `true` sets it.
    pub(super) is_sidechain: bool,
    /// When the record was written, in Unix milliseconds; `None` when it has no time
    /// that can be read.
    pub(super) ts: Option<i64>,
    /// The fields of the record type.
    pub(super) record: RecordFields,
    /// The rows of the content blocks of the line, in order; a title record has one,
    /// its title.
    pub(super) blocks: Vec<BlockRow>,
    /// Working directory of a `user` or `assistant` line, which the project of its
    /// session is taken from; not a column of `messages`. `None` when it is empty.
    pub(super) cwd: Option<Sensitive<String>>,
}

/// The fields of a message row that depend on the record type.
pub(super) enum RecordFields {
    /// A `user` line.
    User(UserFields),
    /// An `assistant` line.
    Assistant(AssistantFields),
    /// A title record and its text, which the session title is taken from.
    Title(TitleKind, Option<Sensitive<String>>),
}

impl RecordFields {
    /// The `type` column: the record type as the transcript names it.
    pub(super) const fn type_name(&self) -> &'static str {
        match self {
            Self::User(_) => "user",
            Self::Assistant(_) => "assistant",
            Self::Title(TitleKind::Ai, _) => "ai-title",
            Self::Title(TitleKind::Custom, _) => "custom-title",
            Self::Title(TitleKind::AgentName, _) => "agent-name",
        }
    }

    /// The `role` column; a title record has none.
    pub(super) const fn role(&self) -> Option<&'static str> {
        match self {
            Self::User(_) => Some("user"),
            Self::Assistant(_) => Some("assistant"),
            Self::Title(..) => None,
        }
    }
}

/// The columns of a `user` line.
pub(super) struct UserFields {
    /// Whether Claude Code injected the line; only `true` sets it.
    pub(super) is_meta: bool,
    /// Whether the line is the summary written by a compaction; only `true` sets it.
    pub(super) is_compact_summary: bool,
    /// Who started the turn (`origin.kind`).
    pub(super) origin_kind: Option<String>,
}

/// The columns of an `assistant` line. The token counts are those of the line's
/// usage; a count past the largest value of the columns' signed 64-bit integer is
/// left out rather than cut to it.
pub(super) struct AssistantFields {
    /// Name of the model as written; `model_id` refers to it.
    pub(super) model: Option<String>,
    /// Effort level of the turn, or of the session when the turn names none.
    pub(super) effort: Option<String>,
    /// Id of the model response (`message.id`).
    pub(super) api_message_id: Option<String>,
    /// Id of the API request.
    pub(super) request_id: Option<String>,
    /// Why the response stopped.
    pub(super) stop_reason: Option<String>,
    /// Input tokens.
    pub(super) in_tok: Option<i64>,
    /// Output tokens.
    pub(super) out_tok: Option<i64>,
    /// Input tokens written to the prompt cache.
    pub(super) cw_tok: Option<i64>,
    /// Input tokens read from the prompt cache.
    pub(super) cr_tok: Option<i64>,
    /// Whether the line carries the final usage of its message
    /// ([`AssistantLine::is_final`]).
    pub(super) is_final: bool,
}

/// A row of the `parse_errors` table, without the file it belongs to.
pub(super) struct IssueRow {
    /// Offset of the line's first byte in the file.
    pub(super) byte_offset: u64,
    /// What went wrong, and where.
    pub(super) issue: ParseIssue,
    /// Version of Claude Code named by the last `user` or `assistant` line before this
    /// one that names a version, when `parse_errors.version` takes that text
    /// ([`is_storable_version`]); `None` when it does not, or until a line of the
    /// reading names a version.
    pub(super) version: Option<String>,
}

/// Turns the pieces of one reading of a transcript file, given in file order, into
/// rows, and counts what their lines hold.
#[derive(Default)]
pub(super) struct RowMapper {
    /// Outcomes of the lines parsed.
    pub(super) parsed: ParseCounters,
    /// Lines skipped for being too long.
    pub(super) oversized_lines: u64,
    /// Records whose time is text that is not a time; a record without one is not
    /// counted.
    pub(super) unparsed_times: u64,
    /// The version that the next issue row gets.
    version: Option<String>,
}

/// The envelope fields of a `user` or `assistant` line.
struct Envelope {
    uuid: Option<String>,
    parent_uuid: Option<String>,
    is_sidechain: Option<Checked<bool>>,
    timestamp: Option<String>,
    cwd: Option<Sensitive<String>>,
    version: Option<String>,
}

/// Takes the envelope fields out of a `user` or `assistant` line; both name them alike.
macro_rules! envelope {
    ($line:ident) => {
        Envelope {
            uuid: $line.uuid,
            parent_uuid: $line.parent_uuid,
            is_sidechain: $line.is_sidechain,
            timestamp: $line.timestamp,
            cwd: $line.cwd,
            version: $line.version,
        }
    };
}

impl RowMapper {
    /// Hands the rows of a piece to `take` in file order, each as soon as its line is
    /// read, so that no more than the rows of one line are held at once. The first
    /// error of `take` ends the mapping: the lines after it are neither read nor
    /// counted, and the error is returned.
    pub(super) fn map_piece<E>(
        &mut self,
        piece: &Piece<'_>,
        mut take: impl FnMut(LineRow) -> Result<(), E>,
    ) -> Result<(), E> {
        match piece {
            Piece::Lines(chunk) => self.map_chunk(chunk, &mut take),
            Piece::Oversized { offset, line } => {
                self.oversized_lines += 1;
                let issue = ParseIssue {
                    category: IssueCategory::Io,
                    line: *line,
                    column: NO_COLUMN,
                    code: IssueCode::ReadFailed,
                };
                take(self.issue_row(*offset, issue))
            }
        }
    }

    fn map_chunk<E>(
        &mut self,
        chunk: &Chunk<'_>,
        take: &mut impl FnMut(LineRow) -> Result<(), E>,
    ) -> Result<(), E> {
        let mut lines = Lines::new(chunk.bytes, chunk.first_line);
        let mut start = 0;
        for line in lines.by_ref() {
            let bytes = &chunk.bytes[start..line.end - 1];
            let position = LinePosition {
                line_no: line.number,
                byte_offset: chunk.offset.saturating_add(widen(start)),
                byte_len: widen(bytes.len()),
                line_hash: xxh3(bytes),
            };
            start = line.end;
            if let Some(row) = self.map_line(position, line.text) {
                take(row)?;
            }
        }
        debug_assert_eq!(lines.consumed(), chunk.bytes.len(), "whole lines only");
        Ok(())
    }

    fn map_line(&mut self, position: LinePosition, text: &[u8]) -> Option<LineRow> {
        let outcome = parse_line(text, position.line_no);
        self.parsed.add(&outcome);
        match outcome {
            Ok(Some(Record::User(line))) => Some(self.user_row(position, *line)),
            Ok(Some(Record::Assistant(line))) => Some(self.assistant_row(position, *line)),
            Ok(Some(Record::Title(kind, line))) => Some(title_row(position, kind, &line)),
            // System lines, attachments, links between sessions and cost states give no row,
            // though the first two are part of the tree.
            Ok(
                None
                | Some(
                    Record::LastPrompt(_)
                    | Record::System(_)
                    | Record::Attachment(_)
                    | Record::ContinuedIn(_)
                    | Record::ForkContext(_)
                    | Record::CostState(_)
                    | Record::Unread(_)
                    | Record::Unknown,
                ),
            ) => None,
            Err(issue) => Some(self.issue_row(position.byte_offset, issue)),
        }
    }

    fn user_row(&mut self, position: LinePosition, line: UserLine) -> LineRow {
        let origin_kind = match line.origin {
            Some(Checked::Valid(origin)) => origin.kind,
            Some(Checked::Mismatched) | None => None,
        };
        let record = RecordFields::User(UserFields {
            is_meta: is_set(line.is_meta),
            is_compact_summary: is_set(line.is_compact_summary),
            origin_kind,
        });
        let blocks = line
            .message
            .and_then(|message| message.content)
            .map_or_else(Vec::new, |content| content_rows(&content, &mut self.parsed));
        self.message_row(position, envelope!(line), record, blocks)
    }

    fn assistant_row(&mut self, position: LinePosition, line: AssistantLine) -> LineRow {
        let is_final = line.is_final();
        let message = line.message.unwrap_or_default();
        let usage = message.usage.unwrap_or_default();
        let record = RecordFields::Assistant(AssistantFields {
            model: non_empty(message.model),
            effort: line.per_turn_effort.or(line.effort),
            api_message_id: non_empty(message.id),
            request_id: non_empty(line.request_id),
            stop_reason: message.stop_reason,
            in_tok: column_int(usage.input_tokens),
            out_tok: column_int(usage.output_tokens),
            cw_tok: column_int(usage.cache_creation_input_tokens),
            cr_tok: column_int(usage.cache_read_input_tokens),
            is_final,
        });
        let blocks = message
            .content
            .map_or_else(Vec::new, |content| content_rows(&content, &mut self.parsed));
        self.message_row(position, envelope!(line), record, blocks)
    }

    /// The row of a `user` or `assistant` line. A version that the line names is the
    /// one that the following issue rows get, or none when it cannot be stored.
    fn message_row(
        &mut self,
        position: LinePosition,
        envelope: Envelope,
        record: RecordFields,
        blocks: Vec<BlockRow>,
    ) -> LineRow {
        if let Some(version) = envelope.version {
            self.version = is_storable_version(&version).then_some(version);
        }
        let ts = envelope.timestamp.and_then(|text| {
            let ts = unix_ms(&text);
            self.unparsed_times += u64::from(ts.is_none());
            ts
        });
        LineRow::Message(Box::new(MessageRow {
            position,
            uuid: non_empty(envelope.uuid),
            parent_uuid: non_empty(envelope.parent_uuid),
            is_sidechain: is_set(envelope.is_sidechain),
            ts,
            record,
            blocks,
            cwd: envelope.cwd.filter(|cwd| !cwd.expose().is_empty()),
        }))
    }

    fn issue_row(&self, byte_offset: u64, issue: ParseIssue) -> LineRow {
        LineRow::Issue(IssueRow {
            byte_offset,
            issue,
            version: self.version.clone(),
        })
    }
}

/// The row of a title record, which has no envelope fields.
fn title_row(position: LinePosition, kind: TitleKind, line: &TitleLine) -> LineRow {
    let text = line.text(kind);
    LineRow::Message(Box::new(MessageRow {
        position,
        uuid: None,
        parent_uuid: None,
        is_sidechain: false,
        ts: None,
        record: RecordFields::Title(kind, text.cloned()),
        blocks: vec![title_block(text)],
        cwd: None,
    }))
}

/// An id or a name, or none when it is empty: empty text names no record, response,
/// request, model, tool call or tool, so it must not match other empty text.
pub(super) fn non_empty(text: Option<String>) -> Option<String> {
    text.filter(|text| !text.is_empty())
}

/// Whether a flag holds `true`; a value of another type does not set it.
fn is_set(flag: Option<Checked<bool>>) -> bool {
    matches!(flag, Some(Checked::Valid(true)))
}

/// Whether `parse_errors.version` takes `text`: 1 to [`MAX_VERSION_BYTES`] ASCII
/// letters, digits and [`VERSION_PUNCTUATION`], as its CHECK in `index/schema/v1.sql`
/// says, so a version kept for issue rows holds at most that many bytes.
fn is_storable_version(text: &str) -> bool {
    (1..=MAX_VERSION_BYTES).contains(&text.len())
        && text
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || VERSION_PUNCTUATION.contains(&byte))
}

/// A count as an index integer; `None` when it does not fit.
fn column_int(count: Option<u64>) -> Option<i64> {
    count.and_then(|count| i64::try_from(count).ok())
}

/// A byte count as a file offset: `usize` is at most 64 bits wide.
fn widen(count: usize) -> u64 {
    u64::try_from(count).unwrap_or(u64::MAX)
}

#[cfg(test)]
mod tests;
