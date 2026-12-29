//! Tolerant field reading shared by the record types, and the macros that declare them.
//!
//! `#[serde(flatten)]` and untagged enums buffer their input, and a raw JSON value
//! cannot be read from that buffer, so the record types use neither. Instead
//! `lenient_struct!` declares a struct together with a hand-written map visitor, and
//! `envelope_record!` adds the fields shared by all conversation records to it.
//!
//! Every field is optional. A missing key or `null` leaves the field `None`. A value of
//! an unexpected type also leaves it `None` and is counted as mismatched, except in a
//! [`Checked`] field, which holds `Checked::Mismatched` so that the value cannot pass
//! for a missing key; a key that the struct does not know is skipped and counted as
//! unknown. Neither fails the line:
//! only text that is not JSON, or JSON that is not an object, fails it. When a key
//! repeats, its last value wins. The error of a failed read names the kind of value
//! at most, never the value: a line can put any text there.
//!
//! A field of text that a person, a model or a tool wrote is read with
//! [`lossy_text`]: an escape of an unpaired UTF-16 surrogate, which no Rust string
//! holds, becomes U+FFFD there instead of costing the whole text. Ids, names, times
//! and other fields that are not such text are read as they are or not at all. A field
//! read with [`short_value`] is read up to a fixed length only, and one read with
//! [`object_with_short_keys`] only when its keys keep to that length.
//!
//! The visitor borrows the raw value of each field from the input, so these types can
//! only be read from a complete line in memory (`serde_json::from_slice`), not from a
//! reader.

use std::borrow::Cow;
use std::fmt;
use std::ops::{AddAssign, RangeInclusive};

use serde::de::{
    Deserialize, DeserializeOwned, Deserializer, Error, IgnoredAny, MapAccess, Unexpected, Visitor,
};
use serde_json::value::RawValue;

use crate::sensitive::Sensitive;

/// The JSON text of `null`, as a raw value holds it.
const NULL: &str = "null";

/// The first byte of a JSON object.
pub(crate) const OBJECT_START: u8 = b'{';

/// What a record type expects to read, as its errors say.
const EXPECTED_OBJECT: &str = "a JSON object";

/// The message for a value that could not be read in place.
const UNREADABLE_VALUE: &str = "a field value could not be read";

/// Most bytes of the JSON text of a name, a count or an object key that is read
/// through [`short_value`] or [`object_with_short_keys`], its quotes and escapes
/// included.
pub(crate) const MAX_SHORT_JSON_BYTES: usize = 1024;

/// The bytes that go on a UTF-8 sequence after its lead byte.
const CONTINUATION_BYTES: RangeInclusive<u8> = 0x80..=0xBF;

/// Counts of the keys of an object that were not read into a field.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FieldTally {
    /// Keys that the record type does not know.
    pub unknown: u32,
    /// Known keys whose value has an unexpected type.
    pub mismatched: u32,
}

impl AddAssign for FieldTally {
    fn add_assign(&mut self, other: Self) {
        self.unknown = self.unknown.saturating_add(other.unknown);
        self.mismatched = self.mismatched.saturating_add(other.mismatched);
    }
}

/// A value that a tolerant field can hold.
pub(crate) trait Lenient: Sized {
    /// Reads the value from its raw JSON; `None` when the JSON has another type.
    fn from_raw(raw: &RawValue) -> Option<Self>;

    /// The tally of the value's own fields; zero for a value without fields.
    fn tally(&self) -> FieldTally {
        FieldTally::default()
    }

    /// Whether the value stands for a value of another type.
    fn is_mismatched(&self) -> bool {
        false
    }
}

/// Reads a value with its `Deserialize` implementation; the error and its message,
/// which can quote the value, are dropped.
pub(crate) fn from_raw_json<T: DeserializeOwned>(raw: &RawValue) -> Option<T> {
    serde_json::from_str(raw.get()).ok()
}

/// Reads a JSON string with one U+FFFD in place of each escape of an unpaired
/// surrogate; all else, paired surrogates too, is kept. `None` when the JSON is no
/// string. A raw value that the line parser took always reads: it checks every
/// escape but the surrogates.
pub(crate) fn lossy_string(raw: &RawValue) -> Option<String> {
    let mut deserializer = serde_json::Deserializer::from_str(raw.get());
    // As bytes, the parser keeps an unpaired surrogate in its WTF-8 form.
    deserializer.deserialize_bytes(LossyStringVisitor).ok()
}

/// [`lossy_string`] for a field of text that a person, a model or a tool wrote.
pub(crate) fn lossy_text(raw: &RawValue) -> Option<Sensitive<String>> {
    lossy_string(raw).map(Sensitive::new)
}

/// Reads a count, or a name of a few words that Claude Code or the API wrote, such as
/// that of a model. `None` when the JSON has another type or is longer than
/// [`MAX_SHORT_JSON_BYTES`]; a longer value is not parsed, since the parser copies a
/// string to decode it, and also to quote it in the error of a count.
pub(crate) fn short_value<T: DeserializeOwned>(raw: &RawValue) -> Option<T> {
    if raw.get().len() > MAX_SHORT_JSON_BYTES {
        return None;
    }
    from_raw_json(raw)
}

/// Reads an object whose keys are all short: `None` when the JSON is no object or when
/// one of its keys takes more than [`MAX_SHORT_JSON_BYTES`]. The struct readers decode a
/// key with escapes to compare it, so a long one would be copied; it is found here
/// without being decoded.
pub(crate) fn object_with_short_keys<T: DeserializeOwned>(raw: &RawValue) -> Option<T> {
    let json = raw.get();
    if json.as_bytes().first() != Some(&OBJECT_START) {
        return None;
    }
    // An object that short has no longer key.
    if json.len() > MAX_SHORT_JSON_BYTES {
        serde_json::from_str::<ShortKeys>(json).ok()?;
    }
    from_raw_json(raw)
}

/// An object whose keys all take at most [`MAX_SHORT_JSON_BYTES`]; reading another one
/// fails. Nothing of the object is kept.
struct ShortKeys;

impl<'de> Deserialize<'de> for ShortKeys {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct KeysVisitor;

        impl<'de> Visitor<'de> for KeysVisitor {
            type Value = ShortKeys;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a JSON object with short keys")
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                while let Some(key) = map.next_key::<&'de RawValue>()? {
                    if key.get().len() > MAX_SHORT_JSON_BYTES {
                        return Err(unreadable_value());
                    }
                    map.next_value::<IgnoredAny>()?;
                }
                Ok(ShortKeys)
            }
        }

        deserializer.deserialize_map(KeysVisitor)
    }
}

/// Implements [`Lenient`] through `Deserialize` for types that need nothing else.
macro_rules! lenient_through_serde {
    ($($ty:ty),* $(,)?) => {
        $(impl Lenient for $ty {
            fn from_raw(raw: &RawValue) -> Option<Self> {
                from_raw_json(raw)
            }
        })*
    };
}

lenient_through_serde!(String, u32, u64, f64);

/// Compares the text: a failed parse would copy a string in the place of the flag into
/// its error, however long it is.
impl Lenient for bool {
    fn from_raw(raw: &RawValue) -> Option<Self> {
        match raw.get() {
            "true" => Some(true),
            "false" => Some(false),
            _ => None,
        }
    }
}

impl Lenient for Box<RawValue> {
    fn from_raw(raw: &RawValue) -> Option<Self> {
        Some(raw.to_owned())
    }
}

impl<T: Lenient> Lenient for Sensitive<T> {
    fn from_raw(raw: &RawValue) -> Option<Self> {
        T::from_raw(raw).map(Self::new)
    }
}

/// A field value that keeps a value of another type apart from a missing key.
///
/// The fields that decide whether a line is a typed prompt use it, so that a value of
/// another type there is treated with care instead of like a missing key. The value
/// is still counted as mismatched.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Checked<T> {
    /// A value of the expected type.
    Valid(T),
    /// A value of another type; it is dropped.
    Mismatched,
}

impl<T> Checked<T> {
    /// The value, when it has the expected type.
    pub fn valid(&self) -> Option<&T> {
        match self {
            Self::Valid(value) => Some(value),
            Self::Mismatched => None,
        }
    }
}

/// Prints the variant and what the value's own `Debug` prints; the transcript types
/// print no text.
impl<T: fmt::Debug> fmt::Debug for Checked<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Valid(value) => f.debug_tuple("Valid").field(value).finish(),
            Self::Mismatched => f.write_str("Mismatched"),
        }
    }
}

impl<T: Lenient> Lenient for Checked<T> {
    fn from_raw(raw: &RawValue) -> Option<Self> {
        Some(T::from_raw(raw).map_or(Self::Mismatched, Self::Valid))
    }

    fn tally(&self) -> FieldTally {
        self.valid().map(Lenient::tally).unwrap_or_default()
    }

    fn is_mismatched(&self) -> bool {
        matches!(self, Self::Mismatched)
    }
}

/// Reads one field with `read`: `None` without a count for `null`; for a value of
/// another type, `None`, or `Checked::Mismatched` in a [`Checked`] field, with a
/// mismatch count.
pub(crate) fn read_field<T: Lenient>(
    raw: &RawValue,
    tally: &mut FieldTally,
    read: impl FnOnce(&RawValue) -> Option<T>,
) -> Option<T> {
    if raw.get() == NULL {
        return None;
    }
    let value = read(raw);
    if value.as_ref().is_none_or(Lenient::is_mismatched) {
        tally.mismatched = tally.mismatched.saturating_add(1);
    }
    value
}

/// The error for a value that is not an object; `kind` names its JSON type.
pub(crate) fn not_an_object<E: Error>(kind: &'static str) -> E {
    E::invalid_type(Unexpected::Other(kind), &EXPECTED_OBJECT)
}

/// The error for a field value that could not be borrowed from the input. It
/// replaces the parser's own error, which quotes the value when the input is a reader
/// or a `serde_json::Value`.
pub(crate) fn unreadable_value<E: Error>() -> E {
    E::custom(UNREADABLE_VALUE)
}

/// Visitor methods that turn down every JSON value but an object with
/// [`not_an_object`]; the `serde` defaults for these quote the value.
macro_rules! reject_all_but_objects {
    () => {
        crate::transcript::envelope::reject_all_but_objects! {
            visit_bool(bool) = "boolean",
            visit_i64(i64) = "integer",
            visit_i128(i128) = "integer",
            visit_u64(u64) = "integer",
            visit_u128(u128) = "integer",
            visit_f64(f64) = "floating point number",
            visit_str(&str) = "string",
            visit_bytes(&[u8]) = "byte array",
        }
    };
    ($($method:ident($ty:ty) = $kind:literal,)*) => {
        $(fn $method<E: ::serde::de::Error>(self, _: $ty) -> Result<Self::Value, E> {
            Err(crate::transcript::envelope::not_an_object($kind))
        })*
    };
}

/// A JSON string (an object key or a type name), borrowed from the input when it
/// has no escapes.
pub(crate) struct JsonStr<'de>(Cow<'de, str>);

impl JsonStr<'_> {
    /// The text of the string.
    pub(crate) fn as_str(&self) -> &str {
        &self.0
    }
}

impl<'de> Deserialize<'de> for JsonStr<'de> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct StrVisitor;

        impl<'de> Visitor<'de> for StrVisitor {
            type Value = JsonStr<'de>;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a string")
            }

            fn visit_borrowed_str<E: Error>(self, text: &'de str) -> Result<Self::Value, E> {
                Ok(JsonStr(Cow::Borrowed(text)))
            }

            fn visit_str<E: Error>(self, text: &str) -> Result<Self::Value, E> {
                Ok(JsonStr(Cow::Owned(text.to_owned())))
            }
        }

        deserializer.deserialize_str(StrVisitor)
    }
}

/// Reads the bytes of a JSON string for [`lossy_string`]; its errors, like those of
/// [`reject_all_but_objects`], name the kind of value only.
struct LossyStringVisitor;

impl Visitor<'_> for LossyStringVisitor {
    type Value = String;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a string")
    }

    fn visit_bytes<E: Error>(self, bytes: &[u8]) -> Result<Self::Value, E> {
        Ok(std::str::from_utf8(bytes).map_or_else(|_| replace_surrogates(bytes), str::to_owned))
    }
}

/// The text of WTF-8 bytes with one U+FFFD for each surrogate in them, where
/// `String::from_utf8_lossy` puts three. A surrogate is three bytes that are invalid
/// one at a time: a lead byte and two continuation bytes; only the lead byte is
/// replaced. U+FFFD takes three bytes too, so the text is as long as the bytes.
fn replace_surrogates(bytes: &[u8]) -> String {
    let mut text = String::with_capacity(bytes.len());
    for chunk in bytes.utf8_chunks() {
        text.push_str(chunk.valid());
        if chunk
            .invalid()
            .first()
            .is_some_and(|byte| !CONTINUATION_BYTES.contains(byte))
        {
            text.push(char::REPLACEMENT_CHARACTER);
        }
    }
    text
}

/// Declares a struct of optional fields that reads a JSON object tolerantly.
///
/// Each field is written `name: Type = "jsonKey",` and becomes `pub name:
/// Option<Type>`; `Type` must implement `Lenient`, whose `from_raw` reads the value
/// unless `via reader` follows the key. The keys listed after `ignoring` belong to the
/// object but are not read, so they are not counted as unknown. The generated `Debug`
/// prints the tally only, never a field.
macro_rules! lenient_struct {
    (@reader) => { crate::transcript::envelope::Lenient::from_raw };
    (@reader $reader:path) => { $reader };
    (
        $(#[$attr:meta])*
        pub struct $name:ident ignoring [$($ignored:literal),* $(,)?] {
            $($(#[$field_attr:meta])* $field:ident: $ty:ty = $key:literal $(via $reader:path)?,)*
        }
    ) => {
        $(#[$attr])*
        #[derive(Default)]
        pub struct $name {
            $($(#[$field_attr])* pub $field: Option<$ty>,)*
            /// Keys of this object that were not read into a field.
            pub tally: crate::transcript::envelope::FieldTally,
        }

        impl $name {
            /// Keys that belong to this object but are not read.
            const IGNORED_KEYS: &'static [&'static str] = &[$($ignored),*];

            /// The tally of this object and of the objects read into its fields.
            pub fn field_tally(&self) -> crate::transcript::envelope::FieldTally {
                let mut total = self.tally;
                $(if let Some(value) = &self.$field {
                    total += crate::transcript::envelope::Lenient::tally(value);
                })*
                total
            }
        }

        impl crate::transcript::envelope::Lenient for $name {
            fn from_raw(raw: &::serde_json::value::RawValue) -> Option<Self> {
                crate::transcript::envelope::from_raw_json(raw)
            }

            fn tally(&self) -> crate::transcript::envelope::FieldTally {
                self.field_tally()
            }
        }

        impl ::std::fmt::Debug for $name {
            fn fmt(&self, f: &mut ::std::fmt::Formatter<'_>) -> ::std::fmt::Result {
                f.debug_struct(stringify!($name))
                    .field("tally", &self.tally)
                    .finish_non_exhaustive()
            }
        }

        impl<'de> ::serde::Deserialize<'de> for $name {
            fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
            where
                D: ::serde::Deserializer<'de>,
            {
                struct FieldVisitor;

                impl<'de> ::serde::de::Visitor<'de> for FieldVisitor {
                    type Value = $name;

                    fn expecting(&self, f: &mut ::std::fmt::Formatter<'_>) -> ::std::fmt::Result {
                        f.write_str("a JSON object")
                    }

                    crate::transcript::envelope::reject_all_but_objects!();

                    fn visit_map<A>(self, mut map: A) -> Result<Self::Value, A::Error>
                    where
                        A: ::serde::de::MapAccess<'de>,
                    {
                        use crate::transcript::envelope::{JsonStr, read_field, unreadable_value};

                        let mut out = <$name>::default();
                        while let Some(key) = map.next_key::<JsonStr<'de>>()? {
                            let raw: &'de ::serde_json::value::RawValue = map
                                .next_value()
                                .map_err(|_| unreadable_value::<A::Error>())?;
                            match key.as_str() {
                                $($key => {
                                    // The value of an earlier key of the same name goes
                                    // first, so that only one is in memory at a time.
                                    out.$field = None;
                                    out.$field = read_field(
                                        raw,
                                        &mut out.tally,
                                        crate::transcript::envelope::lenient_struct!(@reader $($reader)?),
                                    );
                                })*
                                other if <$name>::IGNORED_KEYS.contains(&other) => {}
                                _ => out.tally.unknown = out.tally.unknown.saturating_add(1),
                            }
                        }
                        Ok(out)
                    }
                }

                // Any, not map: a value of another type then reaches the visitor,
                // whose error names its type only.
                deserializer.deserialize_any(FieldVisitor)
            }
        }
    };
}

/// Declares a conversation record (`user`, `assistant`, …): a `lenient_struct!`
/// with the envelope fields that every such record carries, followed by its own. When
/// `via reader` follows the ignored keys, it reads the envelope fields that hold text.
macro_rules! envelope_record {
    (
        $(#[$attr:meta])*
        pub struct $name:ident ignoring [$($ignored:literal),* $(,)?] $(via $reader:path)? {
            $($fields:tt)*
        }
    ) => {
        crate::transcript::envelope::lenient_struct! {
            $(#[$attr])*
            pub struct $name ignoring [
                "type", "userType", "entrypoint", "session_id", "slug", $($ignored),*
            ] {
                /// Id of the record in the conversation tree.
                uuid: String = "uuid" $(via $reader)?,
                /// Id of the parent record; `None` for a root.
                parent_uuid: String = "parentUuid" $(via $reader)?,
                /// Whether the record is part of a subagent's side chain.
                is_sidechain: crate::transcript::envelope::Checked<bool> = "isSidechain",
                /// Session the record belongs to.
                session_id: String = "sessionId" $(via $reader)?,
                /// Subagent that wrote the record; set in subagent files only.
                agent_id: String = "agentId" $(via $reader)?,
                /// When the record was written, as ISO-8601 text; file order does not
                /// follow it.
                timestamp: String = "timestamp" $(via $reader)?,
                /// Working directory of the session.
                cwd: crate::sensitive::Sensitive<String> = "cwd" $(via $reader)?,
                /// Version of Claude Code that wrote the record.
                version: String = "version" $(via $reader)?,
                /// Git branch of the working directory.
                git_branch: crate::sensitive::Sensitive<String> = "gitBranch" $(via $reader)?,
                /// The record this one was copied from, when it came along with a fork
                /// of its session; the session id of the record is then the new one.
                forked_from: crate::transcript::links::ForkedFrom = "forkedFrom"
                    via crate::transcript::envelope::object_with_short_keys,
                $($fields)*
            }
        }
    };
}

pub(crate) use envelope_record;
pub(crate) use lenient_struct;
pub(crate) use reject_all_but_objects;
