//! Transcript reading: tolerant parsing, deduplication and linking of session records.
//!
//! The record types each read one JSON object. Every field is optional; unknown keys
//! and values of an unexpected type are counted, not errors. [`Lines`] splits a
//! buffer into complete lines; the parser opens no file.

mod envelope;
mod lines;
mod records;

pub use envelope::FieldTally;
pub use lines::{FIRST_LINE, Line, Lines};
pub use records::{
    AssistantLine, AssistantMessage, Iterations, LastPromptLine, Origin, OutputTokensDetails,
    TitleKind, TitleLine, Usage, UserLine, UserMessage,
};
