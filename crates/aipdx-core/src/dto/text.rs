//! Text from a transcript or from the user's file system, on its way to the frontend.
//!
//! [`ShownText`] prints a placeholder in its debug output, as [`Sensitive`] does, so a
//! type that holds it can derive `Debug`. Serializing it is the one way the text leaves
//! the wrapper; it has no other accessor.

use serde::{Serialize, Serializer};

use crate::sensitive::Sensitive;

/// Text that a view shows: transcript text, a title, a working directory or a path.
/// It travels as a plain string.
#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export, type = "string"))]
pub struct ShownText(Sensitive<String>);

impl ShownText {
    /// Wraps text for a view.
    pub const fn new(text: String) -> Self {
        Self(Sensitive::new(text))
    }
}

/// Writes the text as a plain string: the one place where the types sent to the
/// frontend expose text.
impl Serialize for ShownText {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.0.expose())
    }
}

#[cfg(test)]
mod tests;
