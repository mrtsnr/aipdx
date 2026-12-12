//! The heap that reading a content list of very many small items takes. This binary
//! has one test, since its allocator counts the allocations of the whole process.

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering};

use aipdx_core::transcript::Content;
use serde_json::value::RawValue;

/// Items of the list: far more than the parser reads.
const ITEMS: usize = 1_000_000;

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

/// A list of `count` zeros: two bytes an item.
fn zeros(count: usize) -> Box<RawValue> {
    let mut list = String::with_capacity(2 * count + 1);
    list.push('[');
    for index in 0..count {
        if index > 0 {
            list.push(',');
        }
        list.push('0');
    }
    list.push(']');
    RawValue::from_string(list).expect("JSON")
}

#[test]
fn a_list_of_many_small_items_takes_less_heap_than_its_own_text() {
    let raw = zeros(ITEMS);
    let start = IN_USE.load(Ordering::SeqCst);
    PEAK.store(start, Ordering::SeqCst);
    let content = Content::parse(&raw);
    let peak = PEAK.load(Ordering::SeqCst) - start;
    let Some(Content::Blocks { blocks, dropped }) = content else {
        panic!("expected blocks");
    };
    assert_eq!((blocks.len(), dropped), (4096, 1_000_000 - 4096));
    // Keeping even a 16-byte reference to every item would take 8 times the text.
    let text_len = raw.get().len();
    assert!(
        peak < text_len,
        "{peak} bytes at the peak, {text_len} of text"
    );
}
