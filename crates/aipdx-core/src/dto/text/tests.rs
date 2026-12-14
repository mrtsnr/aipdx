use std::borrow::Borrow;
use std::fmt::Display;
use std::marker::PhantomData;
use std::ops::Deref;

use serde_json::Value;

use super::ShownText;
use crate::dto::tests::{CANARY, assert_debug_hides_canary};
use crate::sensitive::REDACTED;

/// How many ways to read text the probe asks about.
const PROBED: usize = 5;

/// Tells at compile time which ways to read text `T` offers: each inherent method
/// exists only when its bound holds, otherwise the method of [`Offers`] is picked.
struct Probe<T>(PhantomData<T>);

/// The answer when `T` lacks the trait.
trait Offers {
    fn display(&self) -> bool {
        false
    }
    fn deref(&self) -> bool {
        false
    }
    fn as_ref_str(&self) -> bool {
        false
    }
    fn borrow_str(&self) -> bool {
        false
    }
    fn converts_to_string(&self) -> bool {
        false
    }
}

impl<T> Offers for Probe<T> {}

impl<T: Display> Probe<T> {
    fn display(&self) -> bool {
        true
    }
}

impl<T: Deref> Probe<T> {
    fn deref(&self) -> bool {
        true
    }
}

impl<T: AsRef<str>> Probe<T> {
    fn as_ref_str(&self) -> bool {
        true
    }
}

impl<T: Borrow<str>> Probe<T> {
    fn borrow_str(&self) -> bool {
        true
    }
}

impl<T: Into<String>> Probe<T> {
    fn converts_to_string(&self) -> bool {
        true
    }
}

#[test]
fn serializes_as_a_plain_string() {
    let samples = [
        String::new(),
        " ".to_owned(),
        "\n white space around \t".to_owned(),
        CANARY.to_owned(),
        "two-byte \u{e7}\u{f6}, three-byte \u{65e5}\u{672c}, four-byte \u{1f600}".to_owned(),
        "quote \" backslash \\ newline \n tab \t nul \u{0} end".to_owned(),
        "<system-reminder>kept as it is</system-reminder>".to_owned(),
    ];
    for sample in samples {
        let value = serde_json::to_value(ShownText::new(sample.clone())).expect("serializes");
        assert_eq!(value, Value::String(sample));
    }
}

#[test]
fn debug_is_redacted() {
    let text = ShownText::new(CANARY.to_owned());
    assert_debug_hides_canary(&text);
    assert_debug_hides_canary(&Some(text.clone()));
    assert_debug_hides_canary(&vec![text.clone()]);
    assert!(format!("{text:?}").contains(REDACTED));
}

#[test]
fn gives_out_its_text_only_when_serialized() {
    let shown = Probe::<ShownText>(PhantomData);
    let offered = [
        shown.display(),
        shown.deref(),
        shown.as_ref_str(),
        shown.borrow_str(),
        shown.converts_to_string(),
    ];
    assert_eq!(offered, [false; PROBED]);
    let plain = Probe::<String>(PhantomData);
    let offered = [
        plain.display(),
        plain.deref(),
        plain.as_ref_str(),
        plain.borrow_str(),
        plain.converts_to_string(),
    ];
    assert_eq!(offered, [true; PROBED]);
}

#[cfg(feature = "ts")]
#[test]
fn is_a_string_in_typescript() {
    use ts_rs::{Config, TS};

    let cfg = Config::new();
    assert_eq!(ShownText::inline(&cfg), "string");
    assert_eq!(ShownText::decl(&cfg), "type ShownText = string;");
}
