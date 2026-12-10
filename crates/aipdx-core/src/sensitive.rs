//! A wrapper for values that carry transcript text.
//!
//! The wrapped value never reaches a log, an error message or a debug dump by
//! accident: `Debug` and `Display` print a fixed placeholder, and the type has no
//! `Serialize` implementation, so it cannot be written out without an explicit
//! [`Sensitive::expose`] at the place that is allowed to see the text.

use std::fmt;

use serde::de::Error as _;
use serde::{Deserialize, Deserializer};

/// What `Debug` and `Display` print instead of the wrapped value.
pub const REDACTED: &str = "<redacted>";

/// The message of the error for a wrapped value that could not be read.
const UNREADABLE: &str = "a sensitive value could not be read";

/// A value that carries transcript text. See the module documentation.
#[derive(Clone, Default, PartialEq, Eq, Hash)]
pub struct Sensitive<T>(T);

impl<T> Sensitive<T> {
    /// Wraps a value.
    pub const fn new(value: T) -> Self {
        Self(value)
    }

    /// Gives read access to the wrapped value. Every call site is a place where the
    /// text may leave the wrapper, so keep them few and easy to review.
    pub const fn expose(&self) -> &T {
        &self.0
    }

    /// Unwraps the value; the same rule as for [`Sensitive::expose`] applies.
    pub fn into_inner(self) -> T {
        self.0
    }
}

impl<T> fmt::Debug for Sensitive<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(REDACTED)
    }
}

impl<T> fmt::Display for Sensitive<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(REDACTED)
    }
}

/// Reads the wrapped value as if the wrapper were not there. A failed read gets a
/// fixed message in place of the error of the wrapped type, which can quote the
/// value it turned down; so a value cut short is reported the same way as one of
/// another type.
impl<'de, T: Deserialize<'de>> Deserialize<'de> for Sensitive<T> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        T::deserialize(deserializer)
            .map(Self)
            .map_err(|_| D::Error::custom(UNREADABLE))
    }
}

#[cfg(test)]
mod tests {
    use std::marker::PhantomData;

    use serde::Serialize;

    use super::{REDACTED, Sensitive, UNREADABLE};

    const CANARY: &str = "canary-7f3a-transcript-text";

    /// Tells at compile time whether `T` implements `Serialize`: the inherent method
    /// exists only when the bound holds, otherwise the trait method is picked.
    struct SerializeProbe<T>(PhantomData<T>);

    trait NotSerialize {
        fn is_serialize(&self) -> bool {
            false
        }
    }

    impl<T> NotSerialize for SerializeProbe<T> {}

    impl<T: Serialize> SerializeProbe<T> {
        fn is_serialize(&self) -> bool {
            true
        }
    }

    #[test]
    fn debug_and_display_print_the_placeholder_only() {
        let value = Sensitive::new(String::from(CANARY));
        for output in [
            format!("{value:?}"),
            format!("{value:#?}"),
            format!("{value}"),
            format!("{:?}", Some(&value)),
            format!("{:?}", vec![value.clone()]),
        ] {
            assert!(!output.contains(CANARY), "leaked: {output}");
            assert!(output.contains(REDACTED));
        }
    }

    #[test]
    fn has_no_serialize_implementation() {
        assert!(!SerializeProbe::<Sensitive<String>>(PhantomData).is_serialize());
        assert!(SerializeProbe::<String>(PhantomData).is_serialize());
    }

    #[test]
    fn deserializes_transparently_and_exposes_on_request() {
        let json = format!("{{\"text\":\"{CANARY}\"}}");
        #[derive(serde::Deserialize)]
        struct Record {
            text: Sensitive<String>,
        }
        let record: Record = serde_json::from_str(&json).expect("valid record");
        assert_eq!(record.text.expose(), CANARY);
        assert_eq!(record.text.into_inner(), CANARY);
    }

    #[test]
    fn a_failed_read_does_not_quote_the_value() {
        let bare = format!("\"{CANARY}\"");
        let in_list = format!("[\"{CANARY}\"]");
        let errors = [
            serde_json::from_str::<Sensitive<u32>>(&bare).expect_err("a string is no number"),
            serde_json::from_str::<Sensitive<Vec<u32>>>(&bare).expect_err("a string is no list"),
            serde_json::from_str::<Vec<Sensitive<u32>>>(&in_list)
                .expect_err("a string is no number"),
        ];
        for error in errors {
            for output in [format!("{error}"), format!("{error:?}")] {
                assert!(!output.contains(CANARY), "leaked: {output}");
                assert!(output.contains(UNREADABLE), "other error: {output}");
            }
        }
    }
}
