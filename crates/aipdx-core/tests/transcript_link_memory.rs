//! The heap that reading a line takes for a value that is as long as the line: under
//! each key of the records that only link others, such as a system line or an
//! attachment, and of a cost state, whether the key is read or not; under each key of the
//! mark of a copied line, in every type that has one; under the keys of an origin that
//! hold a message of another agent; in the models of a cost state and their names; and
//! for the largest line that is kept whole. This binary has one test, since its allocator
//! counts the allocations of the whole process.

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering};

use aipdx_core::transcript::{MAX_COST_STATE_MODELS, Record, parse_line};

/// Bytes of a long value: 1 MiB.
const LONG_BYTES: usize = 1 << 20;
/// Most heap that reading a line may take: 64 KiB, the bound that the iterations of a
/// usage have. It has no room for a copy of a long value.
const PEAK_BOUND: usize = 64 << 10;
/// Bytes of the JSON text of the longest name that is kept, its quotes included.
const LONGEST_NAME: usize = 1024;
/// The escape that a long escaped string repeats.
const ESCAPE: &str = r"\n";
/// The keys of the envelope of a conversation line that hold a text.
const ENVELOPE_TEXTS: [&str; 8] = [
    "uuid",
    "parentUuid",
    "sessionId",
    "agentId",
    "timestamp",
    "cwd",
    "version",
    "gitBranch",
];

/// The keys of a model in a cost state that hold a number.
const MODEL_NUMBERS: [&str; 9] = [
    "inputTokens",
    "outputTokens",
    "cacheReadInputTokens",
    "cacheCreationInputTokens",
    "cacheCreationEphemeral5mInputTokens",
    "cacheCreationEphemeral1hInputTokens",
    "thinkingTokens",
    "webSearchRequests",
    "costUSD",
];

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

/// A record type and its keys: those that hold a text and those that hold another
/// value or are not read.
struct Kind {
    name: &'static str,
    texts: Vec<&'static str>,
    others: &'static [&'static str],
    /// Whether a line of the type can be marked as a copy.
    can_be_copied: bool,
}

fn kinds() -> Vec<Kind> {
    vec![
        // The texts of these two have no fixed limit; only their mark is tried.
        Kind {
            name: "user",
            texts: Vec::new(),
            others: &["forkedFrom"],
            can_be_copied: true,
        },
        Kind {
            name: "assistant",
            texts: Vec::new(),
            others: &["forkedFrom"],
            can_be_copied: true,
        },
        Kind {
            name: "system",
            texts: [&ENVELOPE_TEXTS[..], &["subtype", "logicalParentUuid"]].concat(),
            others: &["isSidechain", "content", "forkedFrom", "keyOfALaterVersion"],
            can_be_copied: true,
        },
        Kind {
            name: "attachment",
            texts: ENVELOPE_TEXTS.to_vec(),
            others: &[
                "isSidechain",
                "attachment",
                "rendered",
                "forkedFrom",
                "keyOfALaterVersion",
            ],
            can_be_copied: true,
        },
        Kind {
            name: "continued-in",
            texts: vec!["sessionId", "continuedInSessionId", "timestamp"],
            others: &["keyOfALaterVersion"],
            can_be_copied: false,
        },
        Kind {
            name: "fork-context-ref",
            texts: vec!["agentId", "parentSessionId", "parentLastUuid"],
            others: &["contextLength", "keyOfALaterVersion"],
            can_be_copied: false,
        },
        Kind {
            name: "cost-state",
            texts: vec!["sessionId"],
            others: &[
                "totalCostUSD",
                "startTime",
                "hasUnknownModelCost",
                "modelUsage",
                "totalDuration",
                "keyOfALaterVersion",
            ],
            can_be_copied: false,
        },
    ]
}

/// A JSON string of `bytes` bytes, the quotes included.
fn string_of(bytes: usize) -> String {
    format!("\"{}\"", "x".repeat(bytes - 2))
}

/// Values as long as a line, each with its name in a report.
fn long_values() -> [(&'static str, String); 5] {
    [
        ("string", string_of(LONG_BYTES)),
        (
            "escaped string",
            format!("\"{}\"", ESCAPE.repeat(LONG_BYTES / ESCAPE.len())),
        ),
        ("number", "7".repeat(LONG_BYTES)),
        ("list", format!("[0{}]", ",0".repeat(LONG_BYTES / 2))),
        (
            "object",
            format!(r#"{{"a":0{}}}"#, r#","a":0"#.repeat(LONG_BYTES / 6)),
        ),
    ]
}

/// Lines of a type with a long value or key in the mark of a copied line.
fn marked_lines(kind: &str) -> Vec<(String, String)> {
    let mut lines = Vec::new();
    for (form, value) in long_values() {
        let mut add = |place: &str, mark: String| {
            lines.push((
                format!("{kind}: long {form} in {place} of the mark"),
                format!(r#"{{"type":"{kind}","forkedFrom":{{{mark}}}}}"#),
            ));
        };
        for key in ["sessionId", "messageUuid", "keyOfALaterVersion"] {
            add(key, format!(r#""{key}":{value}"#));
        }
        if value.starts_with('"') {
            add("a key", format!("{value}:0"));
        }
    }
    lines
}

/// User lines with a long message of another agent in their origin, which is not read.
fn lines_from_an_agent() -> Vec<(String, String)> {
    let mut lines = Vec::new();
    for (form, value) in long_values() {
        for key in ["body", "handbackReportText"] {
            lines.push((
                format!("user: long {form} in {key} of the origin"),
                format!(r#"{{"type":"user","origin":{{"kind":"peer","{key}":{value}}}}}"#),
            ));
        }
    }
    lines
}

/// Cost states whose models take nearly the whole line.
fn lines_of_models() -> Vec<(String, String)> {
    let mut lines = Vec::new();
    let mut add = |name: String, models: String| {
        lines.push((
            format!("cost-state: {name}"),
            format!(r#"{{"type":"cost-state","sessionId":"s","modelUsage":{models}}}"#),
        ));
    };
    for (form, value) in long_values() {
        for key in MODEL_NUMBERS.iter().chain(&["keyOfALaterVersion"]) {
            add(
                format!("long {form} in {key} of a model"),
                format!(r#"{{"m":{{"{key}":{value}}}}}"#),
            );
        }
        add(
            format!("long {form} as a model"),
            format!(r#"{{"m":{value}}}"#),
        );
        if value.starts_with('"') {
            add(
                format!("long {form} as a name"),
                format!("{{{value}:{{}}}}"),
            );
            add(
                format!("long {form} as a key of a model"),
                format!(r#"{{"m":{{{value}:0}}}}"#),
            );
        }
    }
    let numbers = MODEL_NUMBERS.map(|key| format!(r#""{key}":1"#)).join(",");
    // Names of the longest length that differ in their first letters.
    let largest = |count: usize| {
        let entries: Vec<_> = (0..count)
            .map(|index| {
                let name = format!("{index:06}{}", "x".repeat(LONGEST_NAME - 8));
                format!(r#""{name}":{{{numbers}}}"#)
            })
            .collect();
        format!("{{{}}}", entries.join(","))
    };
    for count in [1, MAX_COST_STATE_MODELS, 2 * MAX_COST_STATE_MODELS, 1024] {
        add(format!("{count} largest models"), largest(count));
    }
    let models = largest(2 * MAX_COST_STATE_MODELS);
    add(
        "largest models, 50 times".to_owned(),
        vec![models; 50].join(r#","modelUsage":"#),
    );
    let small: Vec<_> = (0..LONG_BYTES / 16)
        .map(|index| format!(r#""{index:06}":{{}}"#))
        .collect();
    add(
        "many small models".to_owned(),
        format!("{{{}}}", small.join(",")),
    );
    lines
}

/// Lines of `kind` with their names in a report: a long value under each key, and every
/// text at its longest, once and with each key repeated.
fn lines_of(kind: &Kind) -> Vec<(String, String)> {
    let mut lines = Vec::new();
    for (form, value) in long_values() {
        for key in kind.texts.iter().chain(kind.others) {
            lines.push((
                format!("{}: long {form} in {key}", kind.name),
                format!(r#"{{"type":"{}","{key}":{value}}}"#, kind.name),
            ));
        }
    }
    let mut longest: String = kind
        .texts
        .iter()
        .map(|key| format!(r#","{key}":{}"#, string_of(LONGEST_NAME)))
        .collect();
    if kind.can_be_copied {
        lines.extend(marked_lines(kind.name));
        let name = string_of(LONGEST_NAME);
        longest += &format!(r#","forkedFrom":{{"sessionId":{name},"messageUuid":{name}}}"#);
    }
    for times in [1, 50] {
        lines.push((
            format!("{}: longest texts, {times} times", kind.name),
            format!(r#"{{"type":"{}"{}}}"#, kind.name, longest.repeat(times)),
        ));
    }
    lines
}

/// Reads `line` and returns the peak of the heap during the read over what was in use
/// before it.
fn peak_of_reading(line: &str, name: &str) -> usize {
    let start = IN_USE.load(Ordering::SeqCst);
    PEAK.store(start, Ordering::SeqCst);
    let record = parse_line(line.as_bytes(), 1);
    let peak = PEAK.load(Ordering::SeqCst) - start;
    let read = !matches!(
        record,
        Err(_) | Ok(None | Some(Record::Unread(_) | Record::Unknown))
    );
    assert!(read, "{name}");
    peak
}

#[test]
fn a_long_value_in_a_line_without_a_message_is_not_copied() {
    let mut too_large = Vec::new();
    let lines: Vec<_> = kinds().iter().flat_map(lines_of).collect();
    for (name, line) in lines
        .into_iter()
        .chain(lines_from_an_agent())
        .chain(lines_of_models())
    {
        let peak = peak_of_reading(&line, &name);
        let report = format!(
            "{name}: {peak} bytes at the peak, {} in the line",
            line.len()
        );
        println!("{report}");
        if peak >= PEAK_BOUND {
            too_large.push(report);
        }
    }
    assert!(too_large.is_empty(), "{too_large:#?}");
}
