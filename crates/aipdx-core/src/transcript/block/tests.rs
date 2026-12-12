//! Content blocks: the keys that each block type ignores.

use super::{ImageBlock, TextBlock, ThinkingBlock, ToolResultBlock, ToolUseBlock};

#[test]
fn each_block_type_ignores_exactly_its_known_keys() {
    let lists = [
        TextBlock::IGNORED_KEYS,
        ThinkingBlock::IGNORED_KEYS,
        ToolUseBlock::IGNORED_KEYS,
        ToolResultBlock::IGNORED_KEYS,
        ImageBlock::IGNORED_KEYS,
    ];
    let expected: [&[&str]; 5] = [
        &["type", "citations"],
        &["type", "signature"],
        &["type", "caller"],
        &["type"],
        &["type"],
    ];
    assert_eq!(lists, expected);
}
