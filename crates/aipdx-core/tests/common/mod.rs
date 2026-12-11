//! Shared helpers of the transcript tests; all fixtures are synthetic.

use aipdx_core::issue::ParseIssue;
use aipdx_core::transcript::{FIRST_LINE, Lines, ParseCounters, Record, parse_line};

/// The outcome of one complete line.
pub type Outcome = Result<Option<Record>, ParseIssue>;

/// Everything a pass over a buffer produced.
pub struct Pass {
    /// Line number and outcome of every complete line, in file order.
    pub outcomes: Vec<(u64, Outcome)>,
    /// Counters over all complete lines.
    pub counters: ParseCounters,
    /// Offset just past the last complete line.
    pub consumed: usize,
    /// Bytes of the unterminated last line.
    pub unconsumed: usize,
}

impl Pass {
    /// The records of the pass, blank lines and issues left out.
    pub fn records(&self) -> Vec<&Record> {
        self.outcomes
            .iter()
            .filter_map(|(_, outcome)| outcome.as_ref().ok().and_then(Option::as_ref))
            .collect()
    }
}

/// Parses every complete line of a buffer that starts at the start of a file.
pub fn parse_buffer(buffer: &[u8]) -> Pass {
    let mut lines = Lines::new(buffer, FIRST_LINE);
    let mut counters = ParseCounters::default();
    let mut outcomes = Vec::new();
    for line in lines.by_ref() {
        let outcome = parse_line(line.text, line.number);
        counters.add(&outcome);
        outcomes.push((line.number, outcome));
    }
    Pass {
        outcomes,
        counters,
        consumed: lines.consumed(),
        unconsumed: lines.unconsumed_len(),
    }
}
