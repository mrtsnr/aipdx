//! The heap that reading one transcript line takes when a large value of the line is
//! a list of very many small items. This binary has one test, since its allocator
//! counts the allocations of the whole process.

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering};

use aipdx_core::transcript::{Record, parse_line};

/// Bytes of each line: 4 MiB.
const LINE_BYTES: usize = 4 << 20;
/// Most heap that reading a line may take, in quarters of the line's length. The
/// list is kept as one copy of its text, which is nearly the whole line, and reading
/// it takes well under a kilobyte more; the quarter above that has room for no
/// second copy, nor for a byte for each item of a list of the smallest items.
const PEAK_QUARTERS: usize = 5;
/// The start and the end of an assistant line whose usage has an iteration list.
const LINE_START: &str = r#"{"type":"assistant","message":{"usage":{"iterations":["#;
const LINE_END: &str = "]}}}";
/// Items of the lists, from one to seven bytes each.
const ITEMS: [&str; 5] = ["0", "{}", "[]", r#""""#, r#"{"a":0}"#];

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

/// An assistant line of at most [`LINE_BYTES`] whose iteration list repeats `item`,
/// and the number of items in it.
fn line_of(item: &str) -> (String, usize) {
    let mut line = String::with_capacity(LINE_BYTES);
    line.push_str(LINE_START);
    let mut count = 0;
    while line.len() + 1 + item.len() + LINE_END.len() <= LINE_BYTES {
        if count > 0 {
            line.push(',');
        }
        line.push_str(item);
        count += 1;
    }
    line.push_str(LINE_END);
    (line, count)
}

/// Reads `line` and returns the peak of the heap during the read over what was in
/// use before it, and the number of iterations read.
fn peak_of_reading(line: &str) -> (usize, Option<usize>) {
    let start = IN_USE.load(Ordering::SeqCst);
    PEAK.store(start, Ordering::SeqCst);
    let record = parse_line(line.as_bytes(), 1);
    let peak = PEAK.load(Ordering::SeqCst) - start;
    let read = match record {
        Ok(Some(Record::Assistant(line))) => line
            .message
            .as_ref()
            .and_then(|message| message.usage.as_ref())
            .and_then(|usage| usage.iterations.as_ref())
            .map(|list| list.len()),
        _ => None,
    };
    (peak, read)
}

#[test]
fn a_line_of_many_small_iterations_takes_one_copy_of_its_list() {
    let mut too_large = Vec::new();
    for item in ITEMS {
        let (line, count) = line_of(item);
        let (peak, read) = peak_of_reading(&line);
        assert_eq!(read, Some(count), "items of {item}");
        let bound = line.len() / 4 * PEAK_QUARTERS;
        let report = format!(
            "{item}: {peak} bytes at the peak, {} in the line",
            line.len()
        );
        println!("{report}");
        if peak >= bound {
            too_large.push(report);
        }
    }
    assert!(too_large.is_empty(), "{too_large:#?}");
}
