//! Splitting a transcript buffer into complete lines.

use std::fmt;

/// Number of the first line of a file.
pub const FIRST_LINE: u64 = 1;

/// The byte order mark that some editors put at the start of a UTF-8 file.
const BYTE_ORDER_MARK: &[u8] = b"\xEF\xBB\xBF";

/// A complete line of a transcript buffer.
pub struct Line<'a> {
    /// One-based line number.
    pub number: u64,
    /// The line without its line feed, and without the byte order mark on the first
    /// line of a file.
    pub text: &'a [u8],
    /// Offset in the buffer just past the line feed.
    pub end: usize,
}

/// Prints the position only; the text is transcript content.
impl fmt::Debug for Line<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Line")
            .field("number", &self.number)
            .field("end", &self.end)
            .finish_non_exhaustive()
    }
}

/// Splits a buffer into complete lines.
///
/// A line is complete when a line feed ends it. The bytes after the last line feed
/// are a line that is still being written: they are not returned, and
/// [`Lines::consumed`] stops before them so that the next read can start there. A
/// carriage return before the line feed is white space to the JSON parser and needs
/// no handling. There is no line length limit.
pub struct Lines<'a> {
    buffer: &'a [u8],
    position: usize,
    next_number: u64,
}

impl<'a> Lines<'a> {
    /// Splits `buffer`, whose first line has number `first_line`. Pass
    /// [`FIRST_LINE`] for a buffer that starts at the start of the file, the only
    /// place where a byte order mark is skipped.
    pub fn new(buffer: &'a [u8], first_line: u64) -> Self {
        Self {
            buffer,
            position: 0,
            next_number: first_line,
        }
    }

    /// Offset in the buffer just past the last complete line returned so far.
    pub fn consumed(&self) -> usize {
        self.position
    }

    /// Bytes from [`Lines::consumed`] to the end of the buffer. Once the iterator is
    /// exhausted, this is the size of the line that is still being written.
    pub fn unconsumed_len(&self) -> usize {
        self.buffer.len() - self.position
    }
}

impl<'a> Iterator for Lines<'a> {
    type Item = Line<'a>;

    fn next(&mut self) -> Option<Line<'a>> {
        let rest = self.buffer.get(self.position..)?;
        let length = rest.iter().position(|byte| *byte == b'\n')?;
        let mut text = rest.get(..length)?;
        if self.next_number == FIRST_LINE && self.position == 0 {
            text = text.strip_prefix(BYTE_ORDER_MARK).unwrap_or(text);
        }
        let end = self.position + length + 1;
        let line = Line {
            number: self.next_number,
            text,
            end,
        };
        self.position = end;
        self.next_number = self.next_number.saturating_add(1);
        Some(line)
    }
}
