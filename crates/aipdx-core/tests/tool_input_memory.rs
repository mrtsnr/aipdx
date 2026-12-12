//! The heap that flattening the input of a known tool takes. This binary has one test,
//! since its allocator counts the allocations of the whole process. It counts the
//! bytes that the code asks for, so the bound holds alike on every platform.

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering};

use aipdx_core::index::schema::flatten_tool_input;
use aipdx_core::sensitive::Sensitive;
use serde_json::value::RawValue;

/// Bytes of each input, at least.
const INPUT_BYTES: usize = 4 << 20;
/// Most heap that flattening one input may take at its peak: a fraction of the input,
/// as the stored text keeps at most 4 KiB of it.
const PEAK_BOUND: usize = 1 << 20;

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

/// An object of `head`, then `item` again and again, joined by commas, and `tail`,
/// together at least [`INPUT_BYTES`] long.
fn repeated(head: &str, item: &str, tail: &str) -> String {
    let mut json = String::with_capacity(INPUT_BYTES + head.len() + item.len() + tail.len());
    json.push_str(head);
    json.push_str(item);
    while json.len() < INPUT_BYTES {
        json.push(',');
        json.push_str(item);
    }
    json.push_str(tail);
    json
}

/// The inputs: a command of one long string, a list of very many small edits, and a
/// short command next to a field that the tool does not keep, a list of very many
/// small objects.
fn inputs() -> [(&'static str, &'static str, String); 3] {
    let command = format!(r#"{{"command":"{}"}}"#, "c".repeat(INPUT_BYTES));
    let edits = repeated(
        r#"{"file_path":"f","edits":["#,
        r#"{"old_string":"o","new_string":"n"}"#,
        "]}",
    );
    let ignored = repeated(r#"{"command":"ls","x":["#, r#"{"":0}"#, "]}");
    [
        ("Bash", "a long command", command),
        ("MultiEdit", "many edits", edits),
        ("Bash", "many ignored objects", ignored),
    ]
}

#[test]
fn flattening_the_input_of_a_known_tool_takes_a_bounded_heap() {
    for (tool, case, input) in inputs() {
        let raw = Sensitive::new(RawValue::from_string(input).expect("JSON"));
        let start = IN_USE.load(Ordering::SeqCst);
        PEAK.store(start, Ordering::SeqCst);
        let flat = flatten_tool_input(tool, &raw);
        let peak = PEAK.load(Ordering::SeqCst) - start;
        let text = flat.text.expose();
        let kept = text.starts_with("command: ") || text.starts_with("file_path: f\n");
        assert!(kept, "{case}: the first field is kept");
        assert!(
            peak < PEAK_BOUND,
            "{case}: {peak} bytes at the peak, {} of input",
            raw.expose().get().len()
        );
    }
}
