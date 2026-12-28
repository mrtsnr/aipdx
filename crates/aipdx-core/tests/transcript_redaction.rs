//! No transcript text reaches the debug output of records, issues or counters.

mod common;

use aipdx_core::transcript::{FIRST_LINE, Lines, ParseCounters, Record, parse_line};

use common::parse_buffer;

/// A marker that stands for transcript text.
const CANARY: &str = "secret canary 4b1d";

/// A marker of one word of letters, digits and `_`: the shape of a type name, and
/// also of many access tokens.
const WORD_CANARY: &str = "canary_4b1d_OneWord_77";

/// Distinct unknown type names in one pass, far more than any real file has.
const MANY_TYPE_NAMES: usize = 200_000;

/// Longest debug output that counters of numbers only can print.
const MAX_COUNTERS_DEBUG_LEN: usize = 1024;

/// Lines that carry the marker in every kind of field, and damaged lines that carry
/// it where a parser error message would quote it.
fn lines() -> Vec<String> {
    [
        r#"{"type":"user","cwd":"/home/user/@","gitBranch":"@","message":{"role":"user","content":"@"},"toolUseResult":{"stdout":"@"},"uuid":"@","futureField":"@","isMeta":"@"}"#,
        r#"{"type":"assistant","message":{"id":"@","model":"@","content":[{"type":"thinking","thinking":"@"},{"type":"tool_use","id":"t","name":"@","input":{"command":"@"}}],"stop_reason":"@","stop_details":{"category":"@","explanation":"@","fallback_credit_token":"@","@":"@"},"usage":{"output_tokens":"@","iterations":["@",{"type":"@","model":"@","input_tokens":"@","@":"@"}],"cache_creation":{"@":"@","ephemeral_5m_input_tokens":"@"},"server_tool_use":{"web_search_requests":"@"},"service_tier":"@","speed":"@","inference_geo":"@","fallback_credit":{"status":"@"}}},"effort":"@"}"#,
        r#"{"type":"user","message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"t","content":"@"}]}}"#,
        r#"{"type":"custom-title","sessionId":"@","customTitle":"@"}"#,
        r#"{"type":"last-prompt","leafUuid":"@","lastPrompt":"@"}"#,
        r#"{"type":"system","subtype":"@","logicalParentUuid":"@","content":"@","level":"@","prompt":"@","url":"@","commandRun":{"@":"@"},"uuid":"@","parentUuid":"@","cwd":"@","gitBranch":"@","isSidechain":"@","timestamp":5,"forkedFrom":{"sessionId":"@","messageUuid":"@","@":"@"},"@":"@"}"#,
        r#"{"type":"attachment","attachment":{"type":"@","@":"@"},"rendered":["@"],"renderedRole":"@","uuid":"@","sessionId":"@","agentId":"@","version":"@","timestamp":"@","cwd":["@"],"forkedFrom":["@"],"@":"@"}"#,
        r#"{"type":"continued-in","sessionId":"@","continuedInSessionId":"@","timestamp":"@","@":"@"}"#,
        r#"{"type":"fork-context-ref","agentId":"@","parentSessionId":["@"],"parentLastUuid":"@","contextLength":"@","@":"@"}"#,
        r#"{"type":"cost-state","sessionId":"@","totalCostUSD":"@","hasUnknownModelCost":"@","modelUsage":{"@":{"inputTokens":"@","@":"@"},"m":"@"},"@":"@"}"#,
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
            Record::System(line) => {
                outputs.push(format!("{:?}", line.cwd));
                outputs.push(format!("{:?}", line.git_branch));
                outputs.push(format!("{:?}", line.is_sidechain));
            }
            Record::Attachment(line) => {
                outputs.push(format!("{:?}", line.cwd));
                outputs.push(format!("{:?}", line.git_branch));
            }
            // None of them has a sensitive field.
            Record::ContinuedIn(_) | Record::ForkContext(_) | Record::CostState(_) => {}
            Record::Unread(_) | Record::Unknown => {}
        }
    }
    assert!(outputs.len() >= 7);
    for output in &outputs {
        assert!(!output.contains(CANARY), "leaked: {output}");
    }
}

#[test]
fn a_line_of_only_a_string_gives_an_issue_without_its_text() {
    for line in [format!("\"{CANARY}\""), format!("\"{WORD_CANARY}\"")] {
        let issue = parse_line(line.as_bytes(), FIRST_LINE).expect_err("not an object");
        for output in [
            issue.to_string(),
            format!("{issue:?}"),
            format!("{issue:#?}"),
        ] {
            assert!(!output.contains(CANARY), "leaked: {output}");
            assert!(!output.contains(WORD_CANARY), "leaked: {output}");
        }
    }
}

#[test]
fn a_type_or_key_of_one_word_is_counted_but_not_kept() {
    let buffer = [
        r#"{"type":"@","payload":1}"#,
        r#"{"type":"@","@":"@"}"#,
        r#"{"type":"user","@":1,"message":{"role":"user","@":true,"content":"hi"}}"#,
        r#"{"type":"assistant","message":{"id":"m","@":1,"usage":{"@":2}}}"#,
    ]
    .map(|line| line.replace('@', WORD_CANARY))
    .join("\n")
        + "\n";
    let pass = parse_buffer(buffer.as_bytes());
    assert_eq!(pass.counters.unknown_types, 2);
    assert_eq!(pass.counters.read, 2);
    assert_eq!(pass.counters.unknown_fields, 4);
    let mut outputs = vec![format!("{:?}", pass.counters)];
    for (_, outcome) in &pass.outcomes {
        outputs.push(format!("{outcome:?}"));
        outputs.push(format!("{outcome:#?}"));
    }
    for output in &outputs {
        assert!(!output.contains(WORD_CANARY), "leaked: {output}");
    }
}

#[test]
fn counters_stay_the_same_size_over_many_distinct_type_names() {
    let mut counters = ParseCounters::default();
    for index in 0..MANY_TYPE_NAMES {
        let line = format!(r#"{{"type":"future-type-{index:06}"}}"#);
        counters.add(&parse_line(line.as_bytes(), FIRST_LINE));
    }
    let expected = ParseCounters {
        unknown_types: u64::try_from(MANY_TYPE_NAMES).expect("fits"),
        ..ParseCounters::default()
    };
    assert_eq!(counters, expected);
    let output = format!("{counters:?}");
    assert!(output.len() <= MAX_COUNTERS_DEBUG_LEN, "{output}");
    assert!(!output.contains("future-type"), "{output}");
}
