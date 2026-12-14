//! Pages of a list and the cursor that asks for the next one.

use serde::{Deserialize, Serialize};

/// Where the next page of a list starts. The frontend treats it as an opaque string and
/// sends back the one it got; only the query that wrote it reads what it holds.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export, type = "string"))]
pub struct Cursor(String);

impl Cursor {
    /// A cursor that holds `text`; only the queries of the index write one.
    pub(crate) const fn new(text: String) -> Self {
        Self(text)
    }

    /// What the cursor holds, for the query that reads it.
    pub(crate) fn as_str(&self) -> &str {
        &self.0
    }
}

/// One page of a list.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct Page<T> {
    /// The items of this page, in the order of the list.
    pub items: Vec<T>,
    /// Where the next page starts; `null` on the last page.
    pub next_cursor: Option<Cursor>,
}

#[cfg(test)]
mod tests;
