//! The heap that flattening the input of a tool takes. This binary has one test, since
//! its allocator counts the allocations of the whole process. It counts the bytes that
//! the code asks for, so the bound holds alike on every platform.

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
/// A tool that Claude Code does not have: every string of its input is kept.
const OTHER_TOOL: &str = "mcp__x";
/// Bytes of the largest object that is read a second time: 1 MiB.
const READ_AGAIN_BYTES: usize = 1 << 20;
/// Most heap that reading an object of [`READ_AGAIN_BYTES`] a second time may take at
/// its peak. Read again, an object keeps every line of every key; of the inputs
/// measured, the one that [`read_again_at_the_limit`] builds takes the most, 34,554,591
/// bytes, about 33 times the object. 35 times leaves room for small changes in what a
/// line takes, and fails when an object read again takes a good deal more.
const READ_AGAIN_PEAK_BOUND: usize = 35 * READ_AGAIN_BYTES;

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

/// An object of at least [`INPUT_BYTES`] of keys that differ, each with a short string,
/// the largest key first.
fn falling_keys() -> String {
    let count = INPUT_BYTES / r#""k0000000":"v","#.len() + 1;
    let keys: Vec<String> = (1..=count)
        .rev()
        .map(|number| format!(r#""k{number:07}":"v""#))
        .collect();
    format!("{{{}}}", keys.join(","))
}

/// An object of short strings under keys that sort last, then of long strings under
/// keys that sort first, the largest first, together at least [`INPUT_BYTES`] long: each
/// long string takes the whole text, so every key after it drops a larger one.
fn long_strings_after_short_ones() -> String {
    let short = 600;
    let long = "x".repeat(5000);
    let count = INPUT_BYTES / long.len() + 1;
    let keys: Vec<String> = (0..short)
        .map(|number| format!(r#""z{number:04}":"v""#))
        .chain(
            (0..count)
                .rev()
                .map(|number| format!(r#""a{number:04}":"{long}""#)),
        )
        .collect();
    format!("{{{}}}", keys.join(","))
}

/// An object of a long string under `a`, a short one under `z`, which the long one
/// drops, `a` again, and keys that differ, each with a short string, together at least
/// [`INPUT_BYTES`] long: a kept key repeats after a larger key was dropped.
fn repeat_after_a_drop() -> String {
    let count = INPUT_BYTES / r#""k0000000":"v","#.len() + 1;
    let keys: Vec<String> = (1..=count)
        .map(|number| format!(r#""k{number:07}":"v""#))
        .collect();
    format!(
        r#"{{"a":"{}","z":"x","a":"y",{}}}"#,
        "x".repeat(5000),
        keys.join(",")
    )
}

/// An object of [`READ_AGAIN_BYTES`] that is read a second time: a long string under
/// `a`, a short one under `z`, which the long one drops, `a` again, then keys of 61
/// bytes, each written with an escape, so that each line holds a copy of its name, and
/// each holding a list of one-byte strings one longer than the lines of the key that
/// fit in the stored text; white space fills the rest.
fn read_again_at_the_limit() -> String {
    let items = vec![r#""v""#; 65].join(",");
    let mut json = format!(r#"{{"a":"{}","z":"x","a":"y""#, "x".repeat(5000));
    for number in 0.. {
        let key = format!(r#","k{number:059}\n":[{items}]"#);
        if json.len() + key.len() >= READ_AGAIN_BYTES {
            break;
        }
        json.push_str(&key);
    }
    json.push_str(&" ".repeat(READ_AGAIN_BYTES - json.len() - 1));
    json.push('}');
    json
}

/// The cases: the tool, a name, the input and how its stored text starts. For a known
/// tool, a command of one long string, a list of very many small edits, and a short
/// command next to a field that the tool does not keep, a list of very many small
/// objects. For another tool, a short string next to a list of very many small objects
/// with or without text, lists or numbers, a list of very many short strings, very many
/// keys, long strings under keys that drop the larger ones, one long string, and a list
/// nested as deep as the input is long. For both, a short string next to one long key
/// with an escape, and for another tool next to a long key written two ways, an escape
/// in each; for a known tool also in an edit. For another tool, very many keys after a
/// kept key that repeats once a larger one was dropped.
fn cases() -> [(&'static str, &'static str, String, &'static str); 18] {
    let command = format!(r#"{{"command":"{}"}}"#, "c".repeat(INPUT_BYTES));
    let edits = repeated(
        r#"{"file_path":"f","edits":["#,
        r#"{"old_string":"o","new_string":"n"}"#,
        "]}",
    );
    let ignored = repeated(r#"{"command":"ls","x":["#, r#"{"":0}"#, "]}");
    let list = |item| repeated(r#"{"a":"ls","k":["#, item, "]}");
    let long_key = "k".repeat(INPUT_BYTES);
    let half_key = "k".repeat(INPUT_BYTES / 2);
    let depth = INPUT_BYTES / 2;
    let deep = format!(
        r#"{{"a":"ls","k":{}"x"{}}}"#,
        "[".repeat(depth),
        "]".repeat(depth)
    );
    [
        ("Bash", "a long command", command, "command: c"),
        ("MultiEdit", "many edits", edits, "file_path: f\n"),
        ("Bash", "many ignored objects", ignored, "command: ls"),
        (
            OTHER_TOOL,
            "many objects of an empty key",
            list(r#"{"":0}"#),
            "a: ls",
        ),
        (
            OTHER_TOOL,
            "many small objects",
            list(r#"{"a":0}"#),
            "a: ls",
        ),
        (
            OTHER_TOOL,
            "many small objects with text",
            list(r#"{"a":"x"}"#),
            "a: ls\na: x\n",
        ),
        (OTHER_TOOL, "many lists of a number", list("[0]"), "a: ls"),
        (OTHER_TOOL, "many numbers", list("0"), "a: ls"),
        (
            OTHER_TOOL,
            "many short strings",
            list(r#""x""#),
            "a: ls\nk: x\n",
        ),
        (OTHER_TOOL, "many keys", falling_keys(), "k0000001: v\n"),
        (
            OTHER_TOOL,
            "long strings after short ones",
            long_strings_after_short_ones(),
            "a0000: x",
        ),
        (
            OTHER_TOOL,
            "a long string",
            format!(r#"{{"q":"{}"}}"#, "c".repeat(INPUT_BYTES)),
            "q: c",
        ),
        (OTHER_TOOL, "a deep list", deep, "a: ls\nk: \\\u{2026}"),
        (
            OTHER_TOOL,
            "a long escaped key",
            format!(r#"{{"a":"ls","{long_key}\n":"x"}}"#),
            "a: ls",
        ),
        (
            OTHER_TOOL,
            "a long key written two ways",
            format!(r#"{{"a":"ls","{half_key}\n":"x","{half_key}\u000a":"y"}}"#),
            "a: ls",
        ),
        (
            "Bash",
            "a long escaped key",
            format!(r#"{{"command":"ls","{long_key}\n":"x"}}"#),
            "command: ls",
        ),
        (
            "MultiEdit",
            "a long escaped key in an edit",
            format!(r#"{{"edits":[{{"{long_key}\n":"x","old_string":"o"}}]}}"#),
            "old_string: o",
        ),
        (
            OTHER_TOOL,
            "a key repeated after a larger one was dropped",
            repeat_after_a_drop(),
            "a: y\nk0000001: v\n",
        ),
    ]
}

/// Flattens `input` for `tool`; gives the stored text and the most heap taken.
fn flatten_and_peak(tool: &str, input: String) -> (String, usize) {
    let raw = Sensitive::new(RawValue::from_string(input).expect("JSON"));
    let begin = IN_USE.load(Ordering::SeqCst);
    PEAK.store(begin, Ordering::SeqCst);
    let flat = flatten_tool_input(tool, &raw);
    let peak = PEAK.load(Ordering::SeqCst) - begin;
    (flat.text.into_inner(), peak)
}

#[test]
fn flattening_tool_input_takes_a_bounded_heap() {
    for (tool, case, input, start) in cases() {
        let bytes = input.len();
        let (text, peak) = flatten_and_peak(tool, input);
        assert!(text.starts_with(start), "{case}: the first field is kept");
        assert!(
            peak < PEAK_BOUND,
            "{case}: {peak} bytes at the peak, {bytes} of input"
        );
    }
    let input = read_again_at_the_limit();
    assert!(input.len() == READ_AGAIN_BYTES);
    let (text, peak) = flatten_and_peak(OTHER_TOOL, input);
    assert!(
        text.starts_with("a: y\nk0"),
        "an object read again: the first field is kept"
    );
    assert!(
        peak < READ_AGAIN_PEAK_BOUND,
        "an object read again: {peak} bytes at the peak"
    );
}
