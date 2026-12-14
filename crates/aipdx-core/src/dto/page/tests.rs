use serde_json::json;

use super::{Cursor, Page};

/// A cursor as the frontend sends it back.
fn cursor(text: &str) -> Cursor {
    serde_json::from_value(json!(text)).expect("a string is a cursor")
}

#[test]
fn serializes_exactly_its_snake_case_fields() {
    let page = Page {
        items: vec![1_u32, 2],
        next_cursor: Some(cursor("next")),
    };
    assert_eq!(
        serde_json::to_value(&page).expect("serializes"),
        json!({"items": [1, 2], "next_cursor": "next"})
    );
}

#[test]
fn the_last_page_has_a_null_cursor_and_may_be_empty() {
    let page: Page<u32> = Page {
        items: Vec::new(),
        next_cursor: None,
    };
    assert_eq!(
        serde_json::to_value(&page).expect("serializes"),
        json!({"items": [], "next_cursor": null})
    );
}

#[test]
fn a_cursor_is_a_plain_string_both_ways() {
    for text in ["", "T:1:2", "\u{e7}\u{65e5}\u{1f600}"] {
        let read = cursor(text);
        assert_eq!(
            serde_json::to_value(&read).expect("serializes"),
            json!(text)
        );
    }
    for other in [
        json!(1),
        json!(null),
        json!(["T"]),
        json!({"ts": 1, "id": 2}),
    ] {
        assert!(serde_json::from_value::<Cursor>(other).is_err());
    }
}

#[cfg(feature = "ts")]
#[test]
fn a_cursor_is_an_opaque_string_in_typescript() {
    use ts_rs::{Config, TS};

    let cfg = Config::new();
    assert_eq!(Cursor::decl(&cfg), "type Cursor = string;");
    let page = Page::<u32>::inline(&cfg);
    assert!(page.contains("\nitems: Array<number>, "), "{page}");
    assert!(page.contains("\nnext_cursor: Cursor | null, }"), "{page}");
}
