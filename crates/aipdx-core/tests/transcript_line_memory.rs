//! The heap that reading one transcript line takes when the iterations of its usage
//! take nearly the whole line: a list of very many small items or of a few long
//! ones, or a long value that is no list. This binary has one test, since its allocator counts the allocations of the
//! whole process.

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering};

use aipdx_core::transcript::{Iterations, Record, parse_line};

/// Bytes of each line: 4 MiB.
const LINE_BYTES: usize = 4 << 20;
/// Most heap that reading a line may take: 64 KiB. Only the number of items is
/// kept, and reading the line takes well under a kilobyte, whatever its length. The
/// bound is a sixty-fourth of the line, so it has no room for a copy of the list or
/// of one of its long items, nor for a byte for each item of any of the lists.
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

/// A value of the iterations, its name in a report and the number of items that
/// reading it gives; `None` for a value that is no list.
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
        name: format!("list of {item}"),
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

/// Long values that are no list.
fn other_values() -> [Case; 3] {
    let escaped = ESCAPE.repeat((VALUE_BYTES - 2) / ESCAPE.len());
    let object_text = long_string(VALUE_BYTES - OBJECT_KEY.len() - 2);
    [
        ("long string", long_string(VALUE_BYTES)),
        ("long escaped string", format!("\"{escaped}\"")),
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
    small.chain(long).chain(other_values()).collect()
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
fn reading_the_iterations_of_a_line_keeps_none_of_them() {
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
