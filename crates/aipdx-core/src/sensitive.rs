//! A wrapper for values that carry transcript text.
//!
//! The wrapped value never reaches a log, an error message or a debug dump by
//! accident: `Debug` and `Display` print a fixed placeholder, and the type has no
//! `Serialize` implementation, so it cannot be written out without an explicit
//! [`Sensitive::expose`] at the place that is allowed to see the text.

use std::fmt;

use serde::{Deserialize, Deserializer};

/// What `Debug` and `Display` print instead of the wrapped value.
pub const REDACTED: &str = "<redacted>";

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

/// Reads the wrapped value as if the wrapper were not there.
impl<'de, T: Deserialize<'de>> Deserialize<'de> for Sensitive<T> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        T::deserialize(deserializer).map(Self)
    }
}

#[cfg(test)]
mod tests {
    use std::marker::PhantomData;

    use serde::Serialize;

    use super::{REDACTED, Sensitive};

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
}
