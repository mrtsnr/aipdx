//! Transcript reading: tolerant parsing, deduplication and linking of session records.
//!
//! The record types each read one JSON object. Every field is optional; unknown keys
//! and values of an unexpected type are counted, not errors.

mod envelope;
mod records;

pub use envelope::FieldTally;
pub use records::{
    AssistantLine, AssistantMessage, Iterations, LastPromptLine, Origin, OutputTokensDetails,
    TitleKind, TitleLine, Usage, UserLine, UserMessage,
};
