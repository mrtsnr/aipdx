//! Transcript reading: tolerant parsing, deduplication and linking of session records.
//!
//! A transcript is a JSON Lines file. [`Lines`] splits a buffer into complete lines
//! and [`parse_line`] turns one line into a [`Record`] in two passes: a probe reads
//! only the record type, then the struct of that type reads the line. Unknown record
//! types and keys are counted, not errors; a line that is not valid UTF-8, or not a
//! JSON object with a string type, becomes a [`ParseIssue`], which holds no text.
//! The parser opens no file: it works on bytes that the caller has read.

mod block;
mod cost_state;
mod envelope;
mod lines;
mod links;
mod probe;
mod records;
#[cfg(test)]
mod tests;
mod text_chunks;
mod usage;

use std::fmt;

use serde::de::DeserializeOwned;

pub use block::{
    Block, Content, ImageBlock, MAX_CONTENT_BLOCKS, TextBlock, ThinkingBlock, ToolResultBlock,
    ToolUseBlock,
};
pub(crate) use block::{read_list, text_block_text};
pub use cost_state::{CostStateLine, MAX_COST_STATE_MODELS, ModelUsage, ModelUsages};
#[cfg(test)]
pub(crate) use envelope::lossy_string;
pub use envelope::{Checked, FieldTally};
pub use lines::{FIRST_LINE, Line, Lines};
pub use links::{AttachmentLine, ContinuedInLine, ForkContextLine, ForkedFrom, SystemLine};
pub use probe::{RecordKind, UNREAD_TYPES};
pub use records::{
    AssistantLine, AssistantMessage, LastPromptLine, Origin, StopDetails, TitleKind, TitleLine,
    UserLine, UserMessage,
};
pub(crate) use text_chunks::{LossyChars, lossy_chars, lossy_chunks};
pub use usage::{
    CacheCreation, Iteration, IterationKind, Iterations, MAX_ITERATIONS, OutputTokensDetails,
    ServerToolUse, Usage,
};

use crate::issue::{IssueCategory, IssueCode, ParseIssue};
use probe::TypeProbe;

/// Version of what the index gets out of a transcript. Each transcript is stored with
/// the version of the parser that read the first bytes of the file.
///
/// It goes up when the same bytes give other index rows than before, whether the
/// change is in the parser or in how the index stores what it gives. It stays when
/// only counters, memory or speed change. It starts at 1: a stored 0 means that the
/// transcript was indexed before versions were stored.
pub const PARSER_VERSION: u32 = 1;

/// One parsed transcript line.
pub enum Record {
    /// An `assistant` line.
    Assistant(Box<AssistantLine>),
    /// A `user` line.
    User(Box<UserLine>),
    /// A session title record of the given kind.
    Title(TitleKind, Box<TitleLine>),
    /// A `last-prompt` record.
    LastPrompt(Box<LastPromptLine>),
    /// A `system` line.
    System(Box<SystemLine>),
    /// An `attachment` line.
    Attachment(Box<AttachmentLine>),
    /// A `continued-in` record.
    ContinuedIn(Box<ContinuedInLine>),
    /// A `fork-context-ref` record.
    ForkContext(Box<ForkContextLine>),
    /// A `cost-state` record.
    CostState(Box<CostStateLine>),
    /// A known record type that this version does not read.
    Unread(&'static str),
    /// A record type that this version does not know; its name is not kept.
    Unknown,
}

impl Record {
    /// Unknown and mismatched keys of the record and of its nested objects.
    pub fn field_tally(&self) -> FieldTally {
        match self {
            Self::Assistant(line) => line.field_tally(),
            Self::User(line) => line.field_tally(),
            Self::Title(_, line) => line.field_tally(),
            Self::LastPrompt(line) => line.field_tally(),
            Self::System(line) => line.field_tally(),
            Self::Attachment(line) => line.field_tally(),
            Self::ContinuedIn(line) => line.field_tally(),
            Self::ForkContext(line) => line.field_tally(),
            Self::CostState(line) => line.field_tally(),
            Self::Unread(_) | Self::Unknown => FieldTally::default(),
        }
    }
}

/// Names the variant; the record types print no field either.
impl fmt::Debug for Record {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Assistant(line) => f.debug_tuple("Assistant").field(line).finish(),
            Self::User(line) => f.debug_tuple("User").field(line).finish(),
            Self::Title(kind, line) => f.debug_tuple("Title").field(kind).field(line).finish(),
            Self::LastPrompt(line) => f.debug_tuple("LastPrompt").field(line).finish(),
            Self::System(line) => f.debug_tuple("System").field(line).finish(),
            Self::Attachment(line) => f.debug_tuple("Attachment").field(line).finish(),
            Self::ContinuedIn(line) => f.debug_tuple("ContinuedIn").field(line).finish(),
            Self::ForkContext(line) => f.debug_tuple("ForkContext").field(line).finish(),
            Self::CostState(line) => f.debug_tuple("CostState").field(line).finish(),
            Self::Unread(name) => f.debug_tuple("Unread").field(name).finish(),
            Self::Unknown => f.write_str("Unknown"),
        }
    }
}

/// Parses one transcript line, given without its line break. `line_number` is the
/// one-based number that a [`ParseIssue`] reports.
///
/// Returns `Ok(None)` for a line of JSON white space only: spaces, tabs and carriage
/// returns. Any other byte, a form feed or a non-breaking space too, goes to the
/// parser.
///
/// # Errors
///
/// A [`ParseIssue`] when the line is not valid UTF-8, is not JSON, is not an object,
/// or has no string `type`, whatever its record type. The issue holds none of the
/// line's text. Read records through this function: read directly with `serde_json`,
/// a record type reports a damaged field value as a data error, not a syntax error.
pub fn parse_line(text: &[u8], line_number: u64) -> Result<Option<Record>, ParseIssue> {
    if text.iter().all(|byte| is_json_white_space(*byte)) {
        return Ok(None);
    }
    let text = std::str::from_utf8(text).map_err(|error| invalid_utf8(&error, line_number))?;
    let issue = |error: serde_json::Error| ParseIssue::from_json_error(&error, line_number);
    let kind = TypeProbe::parse(text).map_err(issue)?.kind();
    let record = match kind {
        RecordKind::Assistant => Record::Assistant(read(text).map_err(issue)?),
        RecordKind::User => Record::User(read(text).map_err(issue)?),
        RecordKind::Title(kind) => Record::Title(kind, read(text).map_err(issue)?),
        RecordKind::LastPrompt => Record::LastPrompt(read(text).map_err(issue)?),
        RecordKind::System => Record::System(read(text).map_err(issue)?),
        RecordKind::Attachment => Record::Attachment(read(text).map_err(issue)?),
        RecordKind::ContinuedIn => Record::ContinuedIn(read(text).map_err(issue)?),
        RecordKind::ForkContext => Record::ForkContext(read(text).map_err(issue)?),
        RecordKind::CostState => Record::CostState(read(text).map_err(issue)?),
        RecordKind::Unread(name) => Record::Unread(name),
        RecordKind::Unknown => Record::Unknown,
    };
    Ok(Some(record))
}

/// Counts of the outcomes of [`parse_line`] over a file.
///
/// The counters hold numbers only: no type name or key of a line is kept, since a
/// line can put any text there, so their size does not grow with the input.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ParseCounters {
    /// Lines read into a record of a known, read type.
    pub read: u64,
    /// Lines of a known type that this version does not read.
    pub unread: u64,
    /// Lines of white space only.
    pub blank: u64,
    /// Lines that could not be parsed.
    pub issues: u64,
    /// Lines of a type that this version does not know.
    pub unknown_types: u64,
    /// Keys that the record and block types do not know, over all read records and
    /// added blocks.
    pub unknown_fields: u64,
    /// Known keys with a value of an unexpected type, over all read records and
    /// added blocks, and iterations of a usage and models of a cost state that could not
    /// be read.
    pub mismatched_fields: u64,
    /// Items read of the content list of a message that are blocks of a type this
    /// version does not know; the items of a tool result list are not counted.
    pub unknown_block_types: u64,
    /// Items read of the content list of a message that are not an object with a
    /// string type; the items of a tool result list are not counted.
    pub invalid_blocks: u64,
    /// Items after the first [`MAX_CONTENT_BLOCKS`] of the content list of a message,
    /// which are skipped without being read and give no block.
    pub dropped_blocks: u64,
    /// Items after the first [`MAX_CONTENT_BLOCKS`] of the content list of a tool
    /// result, which are skipped without being read and give no text.
    pub dropped_result_items: u64,
    /// Items read of the iteration list of a usage whose type is missing, is no string
    /// or is not known to this version.
    pub unknown_iteration_types: u64,
    /// Items after the first [`MAX_ITERATIONS`] of the iteration list of a usage, and
    /// models of a cost state past the [`MAX_COST_STATE_MODELS`] that are kept, all
    /// skipped without being read.
    pub dropped_usage_entries: u64,
}

impl ParseCounters {
    /// Adds the outcome of one line.
    pub fn add(&mut self, outcome: &Result<Option<Record>, ParseIssue>) {
        match outcome {
            Err(_) => self.issues += 1,
            Ok(None) => self.blank += 1,
            Ok(Some(Record::Unread(_))) => self.unread += 1,
            Ok(Some(Record::Unknown)) => self.unknown_types += 1,
            Ok(Some(record)) => {
                self.read += 1;
                self.add_tally(record.field_tally());
                match record {
                    Record::Assistant(line) => self.add_iterations(line),
                    Record::CostState(line) => self.add_models(line),
                    _ => {}
                }
            }
        }
    }

    /// Adds the content blocks of one message, once they are read, and the number of
    /// the list items skipped after them.
    pub fn add_blocks(&mut self, blocks: &[Block], dropped: u64) {
        self.dropped_blocks += dropped;
        for block in blocks {
            match block {
                Block::Unknown => self.unknown_block_types += 1,
                Block::Invalid => self.invalid_blocks += 1,
                known => self.add_tally(known.field_tally()),
            }
        }
    }

    /// Adds the counts of other lines, field by field, such as those of another
    /// transcript.
    pub fn add_counts(&mut self, other: &Self) {
        let Self {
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
        } = *other;
        self.read += read;
        self.unread += unread;
        self.blank += blank;
        self.issues += issues;
        self.unknown_types += unknown_types;
        self.unknown_fields += unknown_fields;
        self.mismatched_fields += mismatched_fields;
        self.unknown_block_types += unknown_block_types;
        self.invalid_blocks += invalid_blocks;
        self.dropped_blocks += dropped_blocks;
        self.dropped_result_items += dropped_result_items;
        self.unknown_iteration_types += unknown_iteration_types;
        self.dropped_usage_entries += dropped_usage_entries;
    }

    /// Adds the counts of the iteration list of one line.
    fn add_iterations(&mut self, line: &AssistantLine) {
        if let Some(list) = line.iterations() {
            self.unknown_iteration_types += list.unknown_types();
            self.dropped_usage_entries += list.dropped();
        }
    }

    /// Adds the number of the models of one cost state that were skipped.
    fn add_models(&mut self, line: &CostStateLine) {
        if let Some(models) = &line.model_usage {
            self.dropped_usage_entries += models.dropped();
        }
    }

    /// Adds the key counts of one object.
    fn add_tally(&mut self, tally: FieldTally) {
        self.unknown_fields += u64::from(tally.unknown);
        self.mismatched_fields += u64::from(tally.mismatched);
    }
}

/// Whether a byte is white space to a JSON parser.
fn is_json_white_space(byte: u8) -> bool {
    matches!(byte, b' ' | b'\t' | b'\n' | b'\r')
}

/// Describes a line that is not valid UTF-8, which JSON text must be. The column is
/// that of the first invalid byte, counted from one like the parser does.
fn invalid_utf8(error: &std::str::Utf8Error, line: u64) -> ParseIssue {
    let column =
        u64::try_from(error.valid_up_to()).map_or(u64::MAX, |valid| valid.saturating_add(1));
    ParseIssue {
        category: IssueCategory::Syntax,
        line,
        column,
        code: IssueCode::InvalidJson,
    }
}

/// Reads a record struct from a whole line.
fn read<T: DeserializeOwned>(text: &str) -> Result<Box<T>, serde_json::Error> {
    serde_json::from_str(text).map(Box::new)
}
