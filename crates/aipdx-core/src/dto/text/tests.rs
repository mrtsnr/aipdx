use serde_json::Value;

use super::ShownText;
use crate::dto::tests::{CANARY, assert_debug_hides_canary};
use crate::sensitive::REDACTED;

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

#[cfg(feature = "ts")]
#[test]
fn is_a_string_in_typescript() {
    use ts_rs::{Config, TS};

    let cfg = Config::new();
    assert_eq!(ShownText::inline(&cfg), "string");
    assert_eq!(ShownText::decl(&cfg), "type ShownText = string;");
}
