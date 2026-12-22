//! The heap that reading one transcript line takes when the iterations of its usage
//! take nearly the whole line: a list of very many small items, of items as large as
//! they are kept or of a few long ones, or a long value that is no list; and when a
//! long value or key of an item or of another part of the usage or the refusal does.
//! This binary has one test, since its allocator counts the allocations of the whole
//! process.

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering};

use aipdx_core::transcript::{Iterations, MAX_ITERATIONS, Record, parse_line};

/// Bytes of each line: 4 MiB.
const LINE_BYTES: usize = 4 << 20;
/// Most heap that reading a line may take: 64 KiB. Only a fixed number of items of a
/// fixed size is kept, whatever the length of the line. The bound is a sixty-fourth of
/// the line, so it has no room for a copy of the list or of one of its long items, nor
/// for a byte for each item of any of the lists of small items.
const PEAK_BOUND: usize = 64 << 10;
/// The start and the end of an assistant line around the value of its iterations.
const LINE_START: &str = r#"{"type":"assistant","message":{"usage":{"iterations":"#;
const LINE_END: &str = "}}}";
/// Bytes left for the value of the iterations in a line of [`LINE_BYTES`].
const VALUE_BYTES: usize = LINE_BYTES - LINE_START.len() - LINE_END.len();
/// Small items that a list repeats, from one to seven bytes each.
const SMALL_ITEMS: [&str; 5] = ["0", "{}", "[]", r#""""#, r#"{"a":0}"#];
/// The numbers of long strings that a list holds.
const LONG_ITEM_COUNTS: [usize; 2] = [1, 4];
/// Bytes of the JSON text of the longest name that is kept, its quotes included.
const LONGEST_NAME: usize = 1024;
/// The names of a usage.
const USAGE_NAMES: [&str; 3] = ["service_tier", "speed", "inference_geo"];
/// The escape that a long escaped string repeats.
const ESCAPE: &str = r"\n";
/// The key of an object that holds a long string.
const OBJECT_KEY: &str = r#""a":"#;

/// The system allocator, counting the bytes in use and their peak.
struct Counting;

static IN_USE: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);

// SAFETY: every call goes to the system allocator unchanged; only counters are added.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        // SAFETY: the caller keeps the contract of `GlobalAlloc::alloc`.
        let pointer = unsafe { System.alloc(layout) };
        if !pointer.is_null() {
            let in_use = IN_USE.fetch_add(layout.size(), Ordering::SeqCst) + layout.size();
            PEAK.fetch_max(in_use, Ordering::SeqCst);
        }
        pointer
    }

    unsafe fn dealloc(&self, pointer: *mut u8, layout: Layout) {
        // SAFETY: the caller keeps the contract of `GlobalAlloc::dealloc`.
        unsafe { System.dealloc(pointer, layout) };
        IN_USE.fetch_sub(layout.size(), Ordering::SeqCst);
    }
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

/// A value of the iterations, with what follows it in the message if anything, its name
/// in a report and the number of items that reading it gives; `None` for a value that is
/// no list.
struct Case {
    name: String,
    value: String,
    len: Option<usize>,
}

/// A list that repeats `item` as often as [`VALUE_BYTES`] allows.
fn small_items(item: &str) -> Case {
    let mut value = String::with_capacity(VALUE_BYTES);
    value.push('[');
    let mut count = 0;
    // A comma before the item and the closing bracket after it.
    while value.len() + 1 + item.len() < VALUE_BYTES {
        if count > 0 {
            value.push(',');
        }
        value.push_str(item);
        count += 1;
    }
    value.push(']');
    Case {
        name: format!("list of {item:.40}"),
        value,
        len: Some(count),
    }
}

/// A list of `count` strings as long as [`VALUE_BYTES`] allows.
fn long_items(count: usize) -> Case {
    // The brackets and the commas take one byte more than there are items.
    let item = long_string((VALUE_BYTES - count - 1) / count);
    Case {
        name: format!("list of long strings: {count}"),
        value: format!("[{}]", vec![item; count].join(",")),
        len: Some(count),
    }
}

/// A JSON string of `bytes` bytes, the quotes included.
fn long_string(bytes: usize) -> String {
    format!("\"{}\"", "x".repeat(bytes - 2))
}

/// A JSON string of at most `bytes` bytes that is escaped all through.
fn long_escaped_string(bytes: usize) -> String {
    format!("\"{}\"", ESCAPE.repeat((bytes - 2) / ESCAPE.len()))
}

/// The largest item that is kept: every field read, with the longest name.
fn largest_item() -> String {
    let model = long_string(LONGEST_NAME);
    format!(
        r#"{{"type":"message","model":{model},"input_tokens":1,"output_tokens":1,"cache_creation_input_tokens":1,"cache_read_input_tokens":1,"cache_creation":{{"ephemeral_5m_input_tokens":1,"ephemeral_1h_input_tokens":1}}}}"#
    )
}

/// More of the largest items than are kept, followed by the names of the usage at their
/// longest: the most that is kept of a usage.
fn largest_usage() -> Case {
    let names: String = USAGE_NAMES
        .map(|key| format!(r#","{key}":{}"#, long_string(LONGEST_NAME)))
        .concat();
    let items = vec![largest_item(); 2 * MAX_ITERATIONS].join(",");
    Case {
        name: "largest usage".to_owned(),
        value: format!("[{items}]{names}"),
        len: Some(2 * MAX_ITERATIONS),
    }
}

/// The largest usage with repeated keys: two lists of iterations, two such usages and
/// two such messages. The last value of a key is the one that is kept.
fn repeated_keys() -> [Case; 3] {
    let Case { value, len, .. } = largest_usage();
    let lists = format!(r#"{value},"iterations":{value}"#);
    let usages = format!(r#"{lists}}},"usage":{{"iterations":{lists}"#);
    let messages = format!(r#"{usages}}}}},"message":{{"usage":{{"iterations":{usages}"#);
    [
        ("iterations", lists),
        ("usage and iterations", usages),
        ("message, usage and iterations", messages),
    ]
    .map(|(keys, value)| Case {
        name: format!("largest usage, repeated {keys}"),
        value,
        len,
    })
}

/// Bytes that a long value or key of [`long_values`] and [`long_keys`] takes: what is
/// left of the line around the longest keys.
const LONG_BYTES: usize = VALUE_BYTES - 64;

/// A case for each of `places`: a name, a value of the iterations with `@` in the place
/// of `text`, and the number of items it has.
fn cases_at(places: &[(&str, &str, usize)], kind: &str, text: &str) -> Vec<Case> {
    places
        .iter()
        .map(|(name, value, len)| Case {
            name: format!("{name}: long {kind}"),
            value: value.replace('@', text),
            len: Some(*len),
        })
        .collect()
}

/// A long value under every kind of key: of an item, of the objects inside a usage and
/// of the usage itself.
fn long_values() -> Vec<Case> {
    let places = [
        ("type", r#"[{"type":@}]"#, 1),
        ("model", r#"[{"model":@}]"#, 1),
        ("count of an item", r#"[{"input_tokens":@}]"#, 1),
        ("unknown key of an item", r#"[{"later_key":@}]"#, 1),
        (
            "cache lifetime of an item",
            r#"[{"cache_creation":{"ephemeral_5m_input_tokens":@}}]"#,
            1,
        ),
        (
            "cache lifetime",
            r#"[],"cache_creation":{"ephemeral_1h_input_tokens":@}"#,
            0,
        ),
        (
            "server tool count",
            r#"[],"server_tool_use":{"web_search_requests":@}"#,
            0,
        ),
        ("cache creation", r#"[],"cache_creation":@"#, 0),
        ("server tool use", r#"[],"server_tool_use":@"#, 0),
        ("service tier", r#"[],"service_tier":@"#, 0),
        ("speed", r#"[],"speed":@"#, 0),
        ("region", r#"[],"inference_geo":@"#, 0),
        ("stop details", r#"[]},"stop_details":{"later_key":@"#, 0),
        ("refusal category", r#"[]},"stop_details":{"category":@"#, 0),
    ];
    [
        ("string", long_string(LONG_BYTES)),
        ("escaped string", long_escaped_string(LONG_BYTES)),
        ("number", "7".repeat(LONG_BYTES)),
    ]
    .iter()
    .flat_map(|(kind, text)| cases_at(&places, kind, text))
    .collect()
}

/// A long key in an item and in each object that is read inside a usage.
fn long_keys() -> Vec<Case> {
    let places = [
        ("item", "[{@:0}]", 1),
        (
            "cache creation of an item",
            r#"[{"cache_creation":{@:0}}]"#,
            1,
        ),
        ("cache creation", r#"[],"cache_creation":{@:0}"#, 0),
        ("server tool use", r#"[],"server_tool_use":{@:0}"#, 0),
        ("stop details", r#"[]},"stop_details":{@:0"#, 0),
    ];
    [
        ("key", long_string(LONG_BYTES)),
        ("escaped key", long_escaped_string(LONG_BYTES)),
    ]
    .iter()
    .flat_map(|(kind, text)| cases_at(&places, kind, text))
    .collect()
}

/// Long values that are no list.
fn other_values() -> [Case; 3] {
    let object_text = long_string(VALUE_BYTES - OBJECT_KEY.len() - 2);
    [
        ("long string", long_string(VALUE_BYTES)),
        ("long escaped string", long_escaped_string(VALUE_BYTES)),
        (
            "object of a long string",
            format!("{{{OBJECT_KEY}{object_text}}}"),
        ),
    ]
    .map(|(name, value)| Case {
        name: format!("{name}, no list"),
        value,
        len: None,
    })
}

fn cases() -> Vec<Case> {
    let small = SMALL_ITEMS.into_iter().map(small_items);
    let long = LONG_ITEM_COUNTS.map(long_items);
    let largest = [small_items(&largest_item()), largest_usage()];
    small
        .chain(long)
        .chain(largest)
        .chain(repeated_keys())
        .chain(long_values())
        .chain(long_keys())
        .chain(other_values())
        .collect()
}

/// Reads `line` and returns the peak of the heap during the read over what was in
/// use before it, and the number of iterations read, when the line is read as an
/// assistant line with a usage.
fn peak_of_reading(line: &str) -> (usize, Option<Option<usize>>) {
    let start = IN_USE.load(Ordering::SeqCst);
    PEAK.store(start, Ordering::SeqCst);
    let record = parse_line(line.as_bytes(), 1);
    let peak = PEAK.load(Ordering::SeqCst) - start;
    let read = match record {
        Ok(Some(Record::Assistant(line))) => line
            .message
            .as_ref()
            .and_then(|message| message.usage.as_ref())
            .map(|usage| usage.iterations.as_ref().map(Iterations::len)),
        _ => None,
    };
    (peak, read)
}

#[test]
fn reading_the_iterations_of_a_line_keeps_a_fixed_number_of_them() {
    let mut too_large = Vec::new();
    for case in cases() {
        let line = format!("{LINE_START}{}{LINE_END}", case.value);
        let (peak, read) = peak_of_reading(&line);
        assert_eq!(read, Some(case.len), "{}", case.name);
        let report = format!(
            "{}: {peak} bytes at the peak, {} in the line",
            case.name,
            line.len()
        );
        println!("{report}");
        if peak >= PEAK_BOUND {
            too_large.push(report);
        }
    }
    assert!(too_large.is_empty(), "{too_large:#?}");
}
