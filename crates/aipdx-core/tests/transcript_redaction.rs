//! No transcript text reaches the debug output of records, issues or counters.

mod common;

use aipdx_core::transcript::{FIRST_LINE, Lines, Record};

use common::parse_buffer;

/// A marker that stands for transcript text. The space keeps it from passing as a
/// type name, which the unknown type counter would keep.
const CANARY: &str = "secret canary 4b1d";

/// Lines that carry the marker in every kind of field, and damaged lines that carry
/// it where a parser error message would quote it.
fn lines() -> Vec<String> {
    [
        r#"{"type":"user","cwd":"/home/user/@","gitBranch":"@","message":{"role":"user","content":"@"},"toolUseResult":{"stdout":"@"},"uuid":"@","futureField":"@","isMeta":"@"}"#,
        r#"{"type":"assistant","message":{"id":"@","model":"@","content":[{"type":"thinking","thinking":"@"},{"type":"tool_use","id":"t","name":"@","input":{"command":"@"}}],"stop_reason":"@","usage":{"output_tokens":"@","iterations":["@"]}},"effort":"@"}"#,
        r#"{"type":"user","message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"t","content":"@"}]}}"#,
        r#"{"type":"custom-title","sessionId":"@","customTitle":"@"}"#,
        r#"{"type":"last-prompt","leafUuid":"@","lastPrompt":"@"}"#,
        r#"{"type":"@","payload":"@"}"#,
        r#"{"type":"user","message":"@"#,
        r#"{"type":"user" "@"}"#,
        r#"{"type":["@"]}"#,
        r#"["@"]"#,
        r#""@""#,
        r#"{"uuid":"@"}"#,
    ]
    .iter()
    .map(|line| line.replace('@', CANARY))
    .collect()
}

#[test]
fn debug_output_of_parsed_lines_holds_no_transcript_text() {
    let buffer = lines().join("\n") + "\n";
    let pass = parse_buffer(buffer.as_bytes());
    assert_eq!(pass.outcomes.len(), lines().len());
    assert!(pass.counters.issues > 0, "some lines must fail");
    assert!(pass.counters.read > 0, "some lines must be read");
    assert_eq!((pass.consumed, pass.unconsumed), (buffer.len(), 0));
    let mut outputs = vec![
        format!("{:?}", pass.counters),
        format!("{:#?}", pass.counters),
    ];
    for (_, outcome) in &pass.outcomes {
        outputs.push(format!("{outcome:?}"));
        outputs.push(format!("{outcome:#?}"));
        if let Err(issue) = outcome {
            outputs.push(issue.to_string());
        }
    }
    for line in Lines::new(buffer.as_bytes(), FIRST_LINE) {
        outputs.push(format!("{line:?}"));
    }
    for output in &outputs {
        assert!(!output.contains(CANARY), "leaked: {output}");
    }
}

#[test]
fn sensitive_fields_print_the_placeholder_only() {
    let buffer = lines().join("\n") + "\n";
    let pass = parse_buffer(buffer.as_bytes());
    let mut outputs = Vec::new();
    for record in pass.records() {
        match record {
            Record::User(line) => {
                outputs.push(format!("{:?}", line.cwd));
                outputs.push(format!("{:?}", line.git_branch));
                outputs.push(format!("{:?}", line.tool_use_result));
                outputs.push(format!("{:?}", line.message.as_ref().map(|m| &m.content)));
            }
            Record::Assistant(line) => {
                outputs.push(format!("{:?}", line.message.as_ref().map(|m| &m.content)));
            }
            Record::Title(kind, line) => outputs.push(format!("{:?}", line.text(*kind))),
            Record::LastPrompt(line) => outputs.push(format!("{:?}", line.last_prompt)),
            Record::Unread(_) | Record::Unknown(_) => {}
        }
    }
    assert!(outputs.len() >= 7);
    for output in &outputs {
        assert!(!output.contains(CANARY), "leaked: {output}");
    }
}
