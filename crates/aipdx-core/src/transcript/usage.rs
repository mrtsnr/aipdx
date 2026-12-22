//! The token usage of a model response: the `usage` object of an assistant message
//! and the objects inside it.

#[cfg(test)]
mod tests;

use std::fmt;

use serde::de::{Deserialize, Deserializer, IgnoredAny, SeqAccess, Visitor};
use serde_json::value::RawValue;

use super::envelope::{Lenient, from_raw_json, lenient_struct};

/// The first byte of a JSON list.
const LIST_START: u8 = b'[';

lenient_struct! {
    /// The `usage` object of an assistant message.
    pub struct Usage ignoring [
        "cache_creation", "server_tool_use", "service_tier", "speed", "inference_geo",
        "fallback_credit",
    ] {
        /// Input tokens.
        input_tokens: u64 = "input_tokens",
        /// Output tokens; they grow over the lines of a message.
        output_tokens: u64 = "output_tokens",
        /// Input tokens written to the prompt cache.
        cache_creation_input_tokens: u64 = "cache_creation_input_tokens",
        /// Input tokens read from the prompt cache.
        cache_read_input_tokens: u64 = "cache_read_input_tokens",
        /// Output token details; present on final lines.
        output_tokens_details: OutputTokensDetails = "output_tokens_details",
        /// Usage of each model call of the response.
        iterations: Iterations = "iterations",
    }
}

/// The `iterations` list of a usage. Its items are counted while the list is read;
/// neither they nor the text of the list are kept, only their number, which is also
/// all that `Debug` prints.
pub struct Iterations {
    /// The number of items.
    len: usize,
}

impl Iterations {
    /// The number of items.
    pub fn len(&self) -> usize {
        self.len
    }

    /// Whether the list has no item.
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }
}

impl fmt::Debug for Iterations {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Iterations")
            .field("len", &self.len())
            .finish()
    }
}

impl Lenient for Iterations {
    fn from_raw(raw: &RawValue) -> Option<Self> {
        // A raw value starts with its first token. A value of another type is left
        // out before it is parsed: the parser's error would decode a string to quote it.
        if raw.get().as_bytes().first() != Some(&LIST_START) {
            return None;
        }
        let ItemCount(len) = from_raw_json(raw)?;
        Some(Self { len })
    }
}

/// The number of items of a JSON list, counted without keeping any of them.
struct ItemCount(usize);

impl<'de> Deserialize<'de> for ItemCount {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer.deserialize_seq(ItemCountVisitor)
    }
}

/// Skips the items of a JSON list and counts them.
struct ItemCountVisitor;

impl<'de> Visitor<'de> for ItemCountVisitor {
    type Value = ItemCount;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a JSON list")
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut items: A) -> Result<Self::Value, A::Error> {
        let mut len = 0;
        while items.next_element::<IgnoredAny>()?.is_some() {
            len += 1;
        }
        Ok(ItemCount(len))
    }
}

lenient_struct! {
    /// The `output_tokens_details` object of a usage.
    pub struct OutputTokensDetails ignoring [] {
        /// Output tokens spent thinking; already part of the output tokens.
        thinking_tokens: u64 = "thinking_tokens",
    }
}
