//! The token usage of a model response: the `usage` object of an assistant message
//! and the objects inside it.

#[cfg(test)]
mod tests;

use std::fmt;

use serde_json::value::RawValue;

use super::block::read_first_items;
use super::envelope::{FieldTally, Lenient, lenient_struct, object_with_short_keys, short_value};

/// Most items of an iteration list that are read, far more than a response has. An item
/// takes about 150 bytes and the name of its model up to a kilobyte more, so the names
/// decide the bound: this many of the largest items stay well under 64 KiB, the most
/// heap that reading a line may take for its iterations however long it is, while 128
/// of them would take twice that for the names alone. Only values nested a great many
/// levels deep take more, since the JSON parser keeps track of each level.
pub const MAX_ITERATIONS: usize = 32;

/// The first byte of a JSON list.
const LIST_START: u8 = b'[';
/// The first byte of a JSON string.
const STRING_START: u8 = b'"';

lenient_struct! {
    /// The `usage` object of an assistant message.
    pub struct Usage ignoring ["fallback_credit"] {
        /// Input tokens.
        input_tokens: u64 = "input_tokens",
        /// Output tokens; they grow over the lines of a message.
        output_tokens: u64 = "output_tokens",
        /// Input tokens written to the prompt cache.
        cache_creation_input_tokens: u64 = "cache_creation_input_tokens",
        /// The same tokens by the lifetime of their cache entry.
        cache_creation: CacheCreation = "cache_creation" via object_with_short_keys,
        /// Input tokens read from the prompt cache.
        cache_read_input_tokens: u64 = "cache_read_input_tokens",
        /// Output token details; present on final lines.
        output_tokens_details: OutputTokensDetails = "output_tokens_details",
        /// Usage of each model call of the response.
        iterations: Iterations = "iterations",
        /// Requests to the tools that the API runs itself.
        server_tool_use: ServerToolUse = "server_tool_use" via object_with_short_keys,
        /// Service tier that answered, such as `standard`, `priority` or `batch`.
        service_tier: String = "service_tier" via short_value,
        /// Speed mode of the request, such as `standard` or `fast`.
        speed: String = "speed" via short_value,
        /// Region where the model ran.
        inference_geo: String = "inference_geo" via short_value,
    }
}

lenient_struct! {
    /// The `cache_creation` object of a usage: the input tokens written to the prompt
    /// cache by the lifetime of their cache entry.
    pub struct CacheCreation ignoring [] {
        /// Input tokens written for five minutes.
        ephemeral_5m_input_tokens: u64 = "ephemeral_5m_input_tokens" via short_value,
        /// Input tokens written for one hour.
        ephemeral_1h_input_tokens: u64 = "ephemeral_1h_input_tokens" via short_value,
    }
}

lenient_struct! {
    /// The `server_tool_use` object of a usage.
    pub struct ServerToolUse ignoring [] {
        /// Web searches.
        web_search_requests: u64 = "web_search_requests" via short_value,
        /// Web pages fetched.
        web_fetch_requests: u64 = "web_fetch_requests" via short_value,
    }
}

/// The `iterations` list of a usage: one item for each model call of the response.
/// Its first [`MAX_ITERATIONS`] items are read; the items after them are only
/// counted. `Debug` prints the counts, never an item.
pub struct Iterations {
    items: Vec<Iteration>,
    /// The number of items of the list, read or not.
    len: usize,
    /// The number of items after the first [`MAX_ITERATIONS`].
    dropped: u64,
    /// The items that are not in `items` though they were looked at.
    tally: FieldTally,
}

impl Iterations {
    /// The items read, in list order. An item that is no object, or one with a key too
    /// long to be a name, is left out and counted as mismatched.
    pub fn items(&self) -> &[Iteration] {
        &self.items
    }

    /// The number of items of the list, whether they were read or not.
    pub fn len(&self) -> usize {
        self.len
    }

    /// Whether the list has no item.
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// The number of items after the first [`MAX_ITERATIONS`], which are skipped
    /// without being read.
    pub fn dropped(&self) -> u64 {
        self.dropped
    }

    /// The number of items read whose type is missing, is no string or is not known
    /// to this version.
    pub fn unknown_types(&self) -> u64 {
        self.items
            .iter()
            .map(|item| u64::from(matches!(item.kind, None | Some(IterationKind::Unknown))))
            .sum()
    }

    /// Reads one item.
    fn push(&mut self, item: &RawValue) {
        self.len += 1;
        match object_with_short_keys(item) {
            Some(iteration) => self.items.push(iteration),
            None => self.tally.mismatched = self.tally.mismatched.saturating_add(1),
        }
    }
}

impl fmt::Debug for Iterations {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Iterations")
            .field("len", &self.len)
            .field("dropped", &self.dropped)
            .field("tally", &self.tally)
            .finish_non_exhaustive()
    }
}

impl Lenient for Iterations {
    fn from_raw(raw: &RawValue) -> Option<Self> {
        // A raw value starts with its first token. A value of another type is left
        // out before it is parsed: the parser's error would decode a string to quote it.
        if raw.get().as_bytes().first() != Some(&LIST_START) {
            return None;
        }
        let mut list = Self {
            items: Vec::new(),
            len: 0,
            dropped: 0,
            tally: FieldTally::default(),
        };
        let dropped = read_first_items(raw, MAX_ITERATIONS, |item| list.push(item))?;
        list.dropped = dropped;
        list.len = list
            .len
            .saturating_add(usize::try_from(dropped).unwrap_or(usize::MAX));
        Some(list)
    }

    fn tally(&self) -> FieldTally {
        let mut total = self.tally;
        for item in &self.items {
            total += item.field_tally();
        }
        total
    }
}

lenient_struct! {
    /// One model call of a response, as its usage lists it.
    pub struct Iteration ignoring [] {
        /// What the call was for.
        kind: IterationKind = "type",
        /// Model that was called, where the list names it.
        model: String = "model" via short_value,
        /// Input tokens.
        input_tokens: u64 = "input_tokens" via short_value,
        /// Output tokens.
        output_tokens: u64 = "output_tokens" via short_value,
        /// Input tokens written to the prompt cache.
        cache_creation_input_tokens: u64 = "cache_creation_input_tokens" via short_value,
        /// The same tokens by the lifetime of their cache entry.
        cache_creation: CacheCreation = "cache_creation" via object_with_short_keys,
        /// Input tokens read from the prompt cache.
        cache_read_input_tokens: u64 = "cache_read_input_tokens" via short_value,
    }
}

/// What a model call of a response was for: the `type` of an iteration.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum IterationKind {
    /// A call that wrote a part of the response (`message`), also one that a later
    /// call to a fallback model replaced.
    Message,
    /// A call that summarized the conversation (`compaction`); the token counts of the
    /// usage itself leave it out.
    Compaction,
    /// A call to an advisor model (`advisor_message`).
    AdvisorMessage,
    /// The last call of a response that a fallback model gave (`fallback_message`).
    FallbackMessage,
    /// A type that this version does not know; its name is not kept.
    Unknown,
}

impl Lenient for IterationKind {
    fn from_raw(raw: &RawValue) -> Option<Self> {
        if raw.get().as_bytes().first() != Some(&STRING_START) {
            return None;
        }
        // A string that is too long is no name that this version knows either.
        Some(match short_value::<String>(raw).as_deref() {
            Some("message") => Self::Message,
            Some("compaction") => Self::Compaction,
            Some("advisor_message") => Self::AdvisorMessage,
            Some("fallback_message") => Self::FallbackMessage,
            _ => Self::Unknown,
        })
    }
}

lenient_struct! {
    /// The `output_tokens_details` object of a usage.
    pub struct OutputTokensDetails ignoring [] {
        /// Output tokens spent thinking; already part of the output tokens.
        thinking_tokens: u64 = "thinking_tokens",
    }
}
