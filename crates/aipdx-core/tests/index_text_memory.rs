//! The heap that indexing a transcript with large content takes: a tool result, and
//! the string content of a message. This binary has one test, since its allocator
//! counts the allocations of the whole process. It is built on Unix only: elsewhere
//! the file gate cannot tell files apart, so a pass reads no transcript.

#![cfg(unix)]

use std::alloc::{GlobalAlloc, Layout, System};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use aipdx_core::index::db::IndexDb;
use aipdx_core::index::scan::{RootState, default_candidates, resolve_roots};
use aipdx_core::index::write::Indexer;
use aipdx_core::safefs::{DenyContext, DenyList, SafeFs};

/// Bytes of the text of the tool result: 8 MiB.
const TEXT_BYTES: usize = 8 << 20;
/// The text items of the list that holds the same text: two of 4 MiB.
const ITEMS: usize = 2;
/// Bytes that storing the text may add to the peak of a pass that stores no text of
/// the same tool result: the 64 KiB it keeps and some more, but not a copy of a
/// text item.
const STORE_ALLOWANCE: usize = 1 << 20;
/// Most bytes the heap may hold at the peak of any of the passes. Reading the line
/// takes about 32 MiB of it, four times the text, before anything is stored: the
/// reader's buffer and the raw content of the message and of the tool result. Storing
/// adds the 64 KiB it keeps. The 4 MiB of room above that holds no more copy of the
/// text, nor room reserved for one, in the pass that stores no text either.
const PEAK_BOUND: usize = 36 << 20;
/// Most bytes the heap may hold at the peak of a pass over a message whose content is
/// a string of the same text. Reading the line takes about 24 MiB, three times the
/// text: the reader's buffer and the raw content of the message. The 4 MiB of room
/// above that holds no copy of the text, decoded or not.
const STRING_PEAK_BOUND: usize = 28 << 20;
/// The kinds of the blocks whose stored length is read back.
const TOOL_RESULT: &str = "tool_result";
const TEXT: &str = "text";
/// The project directory and the transcript in it.
const PROJECT: &str = "-work-alpha";
const TRANSCRIPT: &str = "00000001-0000-4000-8000-000000000000.jsonl";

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

/// A user line whose content is `content`, a JSON value.
fn user_line(content: &str) -> String {
    format!(
        r#"{{"type":"user","cwd":"/work/alpha","timestamp":"2026-01-02T03:04:00Z","message":{{"content":{content}}}}}"#
    )
}

/// A user line whose one block is a tool result with `content`, a JSON value.
fn tool_result_line(content: &str) -> String {
    user_line(&format!(
        r#"[{{"type":"tool_result","tool_use_id":"toolu-1","content":{content}}}]"#
    ))
}

/// The deny list of a home directory whose index lives in `data`.
fn deny_list(home: &Path, data: &Path) -> DenyList {
    DenyList::new(&DenyContext {
        home: home.to_path_buf(),
        claude_config_dirs: vec![home.join(".claude"), home.join(".config").join("claude")],
        anthropic_config_dir: None,
        data_dirs: vec![data.to_path_buf()],
    })
    .expect("a valid context")
}

/// Indexes a home directory that holds one transcript of `line`, and returns the
/// peak of the heap during the pass over what was in use before it, and the length
/// of the text stored for the one block of the kind `kind`.
fn peak_of_indexing(line: &str, kind: &str) -> (usize, i64) {
    let dir = tempfile::tempdir().expect("a temporary directory");
    let base = fs::canonicalize(dir.path()).expect("a real path");
    let (home, data) = (base.join("home"), base.join("data"));
    let transcript: PathBuf = [".claude", "projects", PROJECT, TRANSCRIPT]
        .iter()
        .collect();
    fs::create_dir_all(home.join(&transcript).parent().expect("a parent")).expect("dirs");
    fs::create_dir_all(&data).expect("the data directory");
    fs::write(home.join(&transcript), format!("{line}\n")).expect("the transcript");
    let roots: Vec<_> = resolve_roots(&default_candidates(&home, None), &deny_list(&home, &data))
        .into_iter()
        .filter_map(|report| match report.state {
            RootState::Accepted(root) => Some(root),
            _ => None,
        })
        .collect();
    let real_paths: Vec<PathBuf> = roots
        .iter()
        .map(|root| root.real_path().to_path_buf())
        .collect();
    let gate = SafeFs::new(&real_paths, deny_list(&home, &data)).expect("a gate");
    let mut db = IndexDb::open(&data).expect("an index");
    let mut writer = db.take_writer().expect("the writer");
    let conn = writer.connection();
    let start = IN_USE.load(Ordering::SeqCst);
    PEAK.store(start, Ordering::SeqCst);
    Indexer::new(conn, &gate)
        .run(roots, &AtomicBool::new(false), &mut |_| {})
        .expect("a pass");
    let peak = PEAK.load(Ordering::SeqCst) - start;
    let text_len = conn
        .query_row(
            "SELECT text_len FROM content_blocks WHERE kind = ?1",
            [kind],
            |row| row.get(0),
        )
        .expect("the row of the block");
    (peak, text_len)
}

#[test]
fn indexing_large_content_keeps_the_heap_within_its_bounds() {
    let text = "a".repeat(TEXT_BYTES);
    // Content of another JSON type stores no text, but is read and kept alike.
    let (unstored, unstored_len) = peak_of_indexing(
        &tool_result_line(&format!(r#"{{"data":"{text}"}}"#)),
        TOOL_RESULT,
    );
    assert_eq!(unstored_len, 0);
    assert!(
        unstored < PEAK_BOUND,
        "{unstored} bytes at the peak without stored text"
    );
    // Each text ends with an escape, after a run of text that is lent, not copied.
    let item = format!(
        r#"{{"type":"text","text":"{}\n"}}"#,
        &text[..TEXT_BYTES / ITEMS]
    );
    let contents = [
        format!("\"{text}\\n\""),
        format!("[{}]", [item.as_str(); ITEMS].join(",")),
    ];
    for content in &contents {
        let (peak, text_len) = peak_of_indexing(&tool_result_line(content), TOOL_RESULT);
        assert!(usize::try_from(text_len).expect("a length") >= TEXT_BYTES);
        let added = peak.saturating_sub(unstored);
        assert!(
            added < STORE_ALLOWANCE,
            "{added} bytes more at the peak than without stored text"
        );
        assert!(peak < PEAK_BOUND, "{peak} bytes at the peak");
    }
    // A list of many small items: only the first are read, and no list of them all
    // is built.
    let small_items = format!("[{}0]", "0,".repeat(TEXT_BYTES / 2 - 1));
    let (peak, text_len) = peak_of_indexing(&tool_result_line(&small_items), TOOL_RESULT);
    assert_eq!(text_len, 0);
    assert!(
        peak < PEAK_BOUND,
        "{peak} bytes at the peak with small items"
    );
    // String content of a message, ending with an escape: it is stored from the raw
    // content, not decoded first.
    let (peak, text_len) = peak_of_indexing(&user_line(&format!("\"{text}\\n\"")), TEXT);
    assert!(usize::try_from(text_len).expect("a length") >= TEXT_BYTES);
    assert!(
        peak < STRING_PEAK_BOUND,
        "{peak} bytes at the peak with string content"
    );
}
