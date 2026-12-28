//! The `cost-state` record: the tokens and the cost of a session as Claude Code counts
//! them, in total and for each model, up to the point where the record was written.
//!
//! The numbers are kept as written; nothing is added up or compared here. The memory
//! that reading a record takes does not depend on the length of its values and model
//! names, unless a value is deeply nested: the JSON parser keeps one byte for each open
//! bracket of a value that it skips, once more for each object around it that is read.

use std::fmt;

use serde::de::{Deserializer, MapAccess, Visitor};
use serde_json::value::RawValue;

use super::envelope::{
    Checked, FieldTally, Lenient, OBJECT_START, lenient_struct, object_with_short_keys, read_field,
    short_value,
};

/// Most models of a cost state that are kept, far more than a session uses. The names
/// decide the bound, as for [`MAX_ITERATIONS`](super::MAX_ITERATIONS): each takes up to a
/// kilobyte and what is kept next to it less than 200 bytes, so this many stay well under
/// 64 KiB.
pub const MAX_COST_STATE_MODELS: usize = 32;

lenient_struct! {
    /// A `cost-state` record; a session can have several.
    pub struct CostStateLine ignoring [
        "type", "totalAPIDuration", "totalAPIDurationWithoutRetries", "totalToolDuration",
        "totalDuration", "totalLinesAdded", "totalLinesRemoved", "modelCallCostUSD",
    ] {
        /// Session that the record belongs to.
        session_id: String = "sessionId" via short_value,
        /// What the session has cost, in US dollars.
        total_cost_usd: f64 = "totalCostUSD" via short_value,
        /// A start time, in milliseconds since the Unix epoch. It can differ between the
        /// records of a session.
        start_time: u64 = "startTime" via short_value,
        /// Whether Claude Code knew no price for a model that was used, so that its cost
        /// is not the whole cost. A value of another type does not pass for `false`.
        has_unknown_model_cost: Checked<bool> = "hasUnknownModelCost",
        /// Tokens and cost of each model.
        model_usage: ModelUsages = "modelUsage",
    }
}

/// The `modelUsage` object of a cost state: what each model was used for, by the name of
/// the model. At most [`MAX_COST_STATE_MODELS`] models are kept; more are only counted.
/// `Debug` prints the counts, never a name.
#[derive(Default)]
pub struct ModelUsages {
    entries: Vec<(String, ModelUsage)>,
    /// The number of entries that were skipped since enough models were kept.
    dropped: u64,
    /// The entries that could not be read.
    tally: FieldTally,
}

impl ModelUsages {
    /// The models by their names as written, in the order in which they first come: a
    /// name with a suffix for the long context is another one than the name without it.
    /// When a name repeats, its last value counts. An entry is left out and counted as
    /// mismatched when its value is no object or has a key too long to be a name, or when
    /// its own name is that long or escapes an unpaired surrogate.
    pub fn entries(&self) -> &[(String, ModelUsage)] {
        &self.entries
    }

    /// The number of entries of further models once [`MAX_COST_STATE_MODELS`] are kept,
    /// which are skipped without being read.
    pub fn dropped(&self) -> u64 {
        self.dropped
    }

    /// Reads one entry. An unreadable value or `null` takes the place of an earlier value
    /// of the same name too, as under any other key.
    fn read_entry(&mut self, key: &RawValue, value: &RawValue) {
        // The length is checked before the key is decoded, since that copies it.
        let Some(name) = short_value::<String>(key) else {
            self.tally.mismatched = self.tally.mismatched.saturating_add(1);
            return;
        };
        let earlier = self.entries.iter().position(|(model, _)| *model == name);
        if earlier.is_none() && self.entries.len() == MAX_COST_STATE_MODELS {
            self.dropped = self.dropped.saturating_add(1);
            return;
        }
        let usage = read_field(value, &mut self.tally, object_with_short_keys);
        match (earlier, usage) {
            (Some(at), Some(usage)) => self.entries[at].1 = usage,
            (Some(at), None) => {
                self.entries.remove(at);
            }
            (None, Some(usage)) => self.entries.push((name, usage)),
            (None, None) => {}
        }
    }
}

impl fmt::Debug for ModelUsages {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ModelUsages")
            .field("len", &self.entries.len())
            .field("dropped", &self.dropped)
            .field("tally", &self.tally)
            .finish_non_exhaustive()
    }
}

impl Lenient for ModelUsages {
    fn from_raw(raw: &RawValue) -> Option<Self> {
        // The parser's error for a value of another type would decode a string to quote
        // it, however long it is.
        if raw.get().as_bytes().first() != Some(&OBJECT_START) {
            return None;
        }
        serde_json::Deserializer::from_str(raw.get())
            .deserialize_map(ModelsVisitor)
            .ok()
    }

    fn tally(&self) -> FieldTally {
        let mut total = self.tally;
        for (_, usage) in &self.entries {
            total += usage.field_tally();
        }
        total
    }
}

/// Reads the entries of a `modelUsage` object one at a time.
struct ModelsVisitor;

impl<'de> Visitor<'de> for ModelsVisitor {
    type Value = ModelUsages;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a JSON object")
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
        let mut models = ModelUsages::default();
        while let Some(key) = map.next_key::<&'de RawValue>()? {
            models.read_entry(key, map.next_value()?);
        }
        Ok(models)
    }
}

lenient_struct! {
    /// What one model was used for in a session.
    pub struct ModelUsage ignoring [] {
        /// Input tokens.
        input_tokens: u64 = "inputTokens" via short_value,
        /// Output tokens.
        output_tokens: u64 = "outputTokens" via short_value,
        /// Input tokens read from the prompt cache.
        cache_read_input_tokens: u64 = "cacheReadInputTokens" via short_value,
        /// Input tokens written to the prompt cache.
        cache_creation_input_tokens: u64 = "cacheCreationInputTokens" via short_value,
        /// Those of them written for five minutes; `None` when the record does not say,
        /// which is not the same as zero.
        cache_creation_ephemeral_5m_input_tokens: u64 =
            "cacheCreationEphemeral5mInputTokens" via short_value,
        /// Those of them written for one hour; `None` as above.
        cache_creation_ephemeral_1h_input_tokens: u64 =
            "cacheCreationEphemeral1hInputTokens" via short_value,
        /// Tokens spent thinking.
        thinking_tokens: u64 = "thinkingTokens" via short_value,
        /// Web searches.
        web_search_requests: u64 = "webSearchRequests" via short_value,
        /// What the model has cost, in US dollars.
        cost_usd: f64 = "costUSD" via short_value,
    }
}
