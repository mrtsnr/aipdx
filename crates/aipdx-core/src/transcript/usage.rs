//! The token usage of a model response: the `usage` object of an assistant message
//! and the objects inside it.

#[cfg(test)]
mod tests;

use std::fmt;

use serde::de::{Deserialize, Deserializer, IgnoredAny, SeqAccess, Visitor};
use serde_json::value::RawValue;

use super::envelope::{
    Lenient, from_raw_json, lenient_struct, object_with_short_keys, short_value,
};

/// The first byte of a JSON list.
const LIST_START: u8 = b'[';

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
