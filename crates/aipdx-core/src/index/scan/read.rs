//! Reading a transcript from where indexing stopped.
//!
//! The reader hands out bytes, not lines: every piece ends just past a line feed, and
//! the bytes after the last line feed, a line still being written, stay unread until
//! a later pass. Nothing past the length the file had when it was opened is read. A
//! line longer than [`MAX_LINE_BYTES`] is skipped and reported, so the buffer never
//! holds much more than one such line. Where reading stopped is a [`ResumePoint`],
//! with hashes of the bytes before it; a reader opened at a resume point checks them
//! first, so a file rewritten in place is not read on as if it had only grown.

use std::fmt;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::Path;

use crate::index::hash::xxh3;
use crate::safefs::{FileKey, OpenedFile, SafeFs, SafeFsError};
use crate::transcript::FIRST_LINE;

#[cfg(test)]
mod tests;

/// Longest line handed out, its line feed included; a longer line is skipped.
pub const MAX_LINE_BYTES: usize = 64 << 20;
/// Bytes just before a resume point whose hash is its anchor.
const ANCHOR_WINDOW: usize = 4096;
/// Bytes at the start of a file whose hash is its head hash.
const HEAD_WINDOW: usize = 4096;
/// Most bytes read at once.
const READ_BLOCK: usize = 1 << 20;
/// Buffer capacity that a long line leaves behind and that is given back.
const LARGE_BUFFER: usize = 8 << 20;
/// Buffer capacity kept once a long line is handed out or skipped.
const SHRUNK_BUFFER: usize = 1 << 20;
const LINE_FEED: u8 = b'\n';

/// Where reading of a file stopped: at its start or just past a line feed, with the
/// hashes that tell whether the bytes before it are still the ones read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ResumePoint {
    /// Bytes read from the start of the file.
    pub offset: u64,
    /// Lines read, skipped ones included.
    pub lines: u64,
    /// Hash of the up to 4096 bytes just before `offset`; `None` at the start.
    pub anchor_hash: Option<i64>,
    /// Hash of the first 4096 bytes of the file, or of all bytes before `offset` while
    /// there are fewer; `None` at the start. A resume point without one is checked by
    /// its anchor alone.
    pub head_hash: Option<i64>,
}

/// Where a reader starts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Start {
    /// At the start of the file.
    Beginning,
    /// At the resume point of an earlier pass.
    Resume(ResumePoint),
}

/// The opened file as it was when it was opened.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FileState {
    /// Size in bytes; nothing past it is read.
    pub len: u64,
    /// Modification time in nanoseconds since the Unix epoch, when known.
    pub modified_ns: Option<i64>,
    /// Identity of the file.
    pub key: FileKey,
}

/// Complete lines of a transcript, each with its line feed and with the carriage
/// return before it, if any.
pub struct Chunk<'a> {
    /// The lines.
    pub bytes: &'a [u8],
    /// Offset of the first byte in the file.
    pub offset: u64,
    /// Number of the first line, counted from [`FIRST_LINE`].
    pub first_line: u64,
}

/// Prints the position and size only; the bytes are transcript content.
impl fmt::Debug for Chunk<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Chunk")
            .field("offset", &self.offset)
            .field("first_line", &self.first_line)
            .field("len", &self.bytes.len())
            .finish()
    }
}

/// What a reader hands out.
#[derive(Debug)]
pub enum Piece<'a> {
    /// Complete lines, none longer than [`MAX_LINE_BYTES`].
    Lines(Chunk<'a>),
    /// A line longer than [`MAX_LINE_BYTES`], skipped.
    Oversized {
        /// Offset of its first byte in the file.
        offset: u64,
        /// Its number, counted from [`FIRST_LINE`].
        line: u64,
    },
}

/// Why a transcript is not read on from where indexing stopped: it is another file,
/// the reading state the index keeps for it is not valid or cannot be checked, or the
/// bytes before its resume point are no longer the ones read.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum RewriteReason {
    /// The file under the path has another device or inode number than the one the
    /// index keeps for the path: it is taken to be another file.
    ///
    /// The device number is part of the comparison, and some file systems do not keep
    /// it from one mount to the next: btrfs, for one, numbers a file system when it is
    /// mounted. Where it differs, for example after a restart, every transcript below
    /// the root has another key, so it is counted as rewritten and not read, although
    /// no file changed.
    ///
    /// The index keeps only the `device:inode` text of a [`FileKey`], without its
    /// birth time, so a file created again under the path with the old inode number
    /// has the same text and is classified like the file indexed: it may be left
    /// alone as unchanged, or read on from the resume point, where only the hashes of
    /// the [`ResumePoint`] can tell it apart.
    KeyChanged,
    /// The file is shorter than the resume point.
    Shrunk,
    /// The resume point past the start keeps no anchor hash to check.
    MissingAnchor,
    /// The bytes just before the resume point changed.
    AnchorMismatch,
    /// The first bytes of the file changed.
    HeadMismatch,
    /// The index keeps a negative read offset or line count for the file, which no
    /// pass writes.
    InvalidState,
}

impl fmt::Display for RewriteReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let text = match self {
            Self::KeyChanged => "it is another file than the one indexed",
            Self::Shrunk => "it is shorter than the part already read",
            Self::MissingAnchor => "no hash of the part already read was kept",
            Self::AnchorMismatch => "the end of the part already read changed",
            Self::HeadMismatch => "the start of the file changed",
            Self::InvalidState => "the stored reading state of the file is not valid",
        };
        f.write_str(text)
    }
}

/// Why a transcript could not be read. Holds no path and no content.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReadError {
    /// The file no longer exists.
    Gone,
    /// The name leads to another file than the one listed, or the file changed while it
    /// was being opened.
    Changed,
    /// The file was rewritten since the resume point was taken.
    Rewritten(RewriteReason),
    /// The platform offers no way to open files safely yet.
    Unsupported,
    /// The gate refused the file for another reason; it is not gone.
    Refused(SafeFsError),
    /// Reading failed.
    Io(io::ErrorKind),
}

impl fmt::Display for ReadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let text = match self {
            Self::Gone => "the transcript no longer exists",
            Self::Changed => "the transcript is no longer the file that was listed",
            Self::Rewritten(reason) => return write!(f, "the transcript was rewritten: {reason}"),
            Self::Unsupported => "reading transcripts is not supported on this platform",
            Self::Refused(error) => return write!(f, "the transcript was refused: {error}"),
            Self::Io(kind) => return write!(f, "the transcript could not be read: {kind}"),
        };
        f.write_str(text)
    }
}

impl std::error::Error for ReadError {}

impl From<SafeFsError> for ReadError {
    fn from(error: SafeFsError) -> Self {
        match error {
            SafeFsError::NotFound => Self::Gone,
            SafeFsError::Changed => Self::Changed,
            SafeFsError::Unsupported => Self::Unsupported,
            other => Self::Refused(other),
        }
    }
}

/// A transcript opened through the gate, read from a resume point up to its length at
/// opening.
pub struct AppendReader {
    tail: Tail<OpenedFile>,
    state: FileState,
}

impl AppendReader {
    /// Opens a transcript through the gate, checks that it is the file a listing found
    /// under the key `expected` and, from a resume point, that the hashes of the bytes
    /// before it still hold; then stands at `start`.
    ///
    /// # Errors
    /// [`ReadError::Gone`] when the file no longer exists; [`ReadError::Changed`] when
    /// it is another file than the one listed; [`ReadError::Rewritten`] when it is
    /// shorter than the resume point or a hash of the bytes before it does not hold;
    /// [`ReadError::Unsupported`] or
    /// [`ReadError::Refused`] when the gate does not open it, a file larger than the
    /// gate's size limit included; [`ReadError::Io`] when reading fails.
    pub fn open(
        gate: &SafeFs,
        path: &Path,
        expected: FileKey,
        start: Start,
    ) -> Result<Self, ReadError> {
        let file = gate.open(path)?;
        if file.key() != expected {
            return Err(ReadError::Changed);
        }
        let state = FileState {
            len: file.len(),
            modified_ns: file.modified_ns(),
            key: file.key(),
        };
        let tail = Tail::new(file, state.len, start, Limits::DEFAULT)?;
        Ok(Self { tail, state })
    }

    /// The next piece: complete lines up to the last line feed read, or a line longer
    /// than [`MAX_LINE_BYTES`], skipped. `None` once the length at opening is reached;
    /// the bytes after the last line feed stay unread.
    ///
    /// # Errors
    /// [`ReadError::Io`] when reading fails, also when the file got shorter than its
    /// length at opening. An error is final: every later call returns the same error
    /// and hands out nothing, [`Self::resume_point`] stays where the last piece handed
    /// out left it, and [`Self::at_end`] stays false.
    pub fn next_piece(&mut self) -> Result<Option<Piece<'_>>, ReadError> {
        self.tail.next_piece()
    }

    /// Where reading stands after the pieces handed out so far; after an error, after
    /// the last piece handed out before it.
    pub fn resume_point(&self) -> ResumePoint {
        self.tail.resume_point()
    }

    /// The file as it was when it was opened.
    pub const fn file_state(&self) -> FileState {
        self.state
    }

    /// Tells whether the file was read up to its length at opening and no piece is
    /// left: [`Self::next_piece`] returns `None`. An unfinished last line may remain.
    /// Never after an error.
    pub fn at_end(&self) -> bool {
        self.tail.at_end()
    }
}

/// Sizes the reader works with.
#[derive(Clone, Copy)]
struct Limits {
    max_line: usize,
    read_block: usize,
    large_buffer: usize,
    shrunk_buffer: usize,
}

impl Limits {
    const DEFAULT: Self = Self {
        max_line: MAX_LINE_BYTES,
        read_block: READ_BLOCK,
        large_buffer: LARGE_BUFFER,
        shrunk_buffer: SHRUNK_BUFFER,
    };
}

/// The bytes the hashes of the resume point are taken of.
#[derive(Default)]
struct Context {
    /// The up to [`ANCHOR_WINDOW`] bytes just before the resume point.
    window: Vec<u8>,
    /// The up to [`HEAD_WINDOW`] first bytes of the file before the resume point.
    head: Vec<u8>,
}

impl Context {
    /// Takes in the bytes that the resume point just moved past.
    fn remember(&mut self, bytes: &[u8]) {
        self.extend_head(bytes);
        self.slide_window(bytes);
    }

    /// Bytes the head lacks before it covers its whole window.
    fn head_room(&self) -> usize {
        HEAD_WINDOW.saturating_sub(self.head.len())
    }

    /// Adds the first of `bytes`, which follow the head in the file, while there is room.
    fn extend_head(&mut self, bytes: &[u8]) {
        let room = self.head_room().min(bytes.len());
        self.head.extend_from_slice(&bytes[..room]);
    }

    /// Adds `bytes`, which end at the resume point, to the window and drops what falls
    /// out of it.
    fn slide_window(&mut self, bytes: &[u8]) {
        let kept = ANCHOR_WINDOW
            .saturating_sub(bytes.len())
            .min(self.window.len());
        self.window.drain(..self.window.len().saturating_sub(kept));
        self.window
            .extend_from_slice(&bytes[bytes.len().saturating_sub(ANCHOR_WINDOW)..]);
    }
}

/// A line too long to hand out, being skipped.
#[derive(Clone, Copy)]
struct Skipped {
    offset: u64,
    line: u64,
}

/// What reading on found, before anything of it is handed out.
enum Found {
    /// Complete lines, up to this index of the buffer.
    Lines(usize),
    /// A skipped line, now passed.
    Oversized(Skipped),
}

/// What reading answers when it would not move on, or would hold more than the line
/// limit: a broken rule of the reader. Its own limits never lead to the first, and no
/// limits lead to the second.
const STALLED: ReadError = ReadError::Io(io::ErrorKind::Other);

/// The reader itself, over any source that reads and seeks.
struct Tail<R> {
    reader: R,
    /// Length at opening: nothing past it is read.
    len: u64,
    /// Offset in the file of the end of `buf`.
    pos: u64,
    buf: Vec<u8>,
    /// `buf[..start]` was handed out and is dropped at the next call.
    start: usize,
    /// `buf[start..unscanned]` holds no line feed.
    unscanned: usize,
    /// Offset and line count of the resume point.
    offset: u64,
    lines: u64,
    context: Context,
    skipping: Option<Skipped>,
    limits: Limits,
    /// The error a call returned; every later call returns it again.
    failure: Option<ReadError>,
}

impl<R: Read + Seek> Tail<R> {
    /// Stands at `start` of a source whose length at opening is `len`.
    fn new(reader: R, len: u64, start: Start, limits: Limits) -> Result<Self, ReadError> {
        let (offset, lines) = match start {
            Start::Beginning => (0, 0),
            Start::Resume(point) => (point.offset, point.lines),
        };
        if offset > len {
            return Err(ReadError::Rewritten(RewriteReason::Shrunk));
        }
        let mut tail = Self {
            reader,
            len,
            pos: offset,
            buf: Vec::new(),
            start: 0,
            unscanned: 0,
            offset,
            lines,
            context: Context::default(),
            skipping: None,
            limits,
            failure: None,
        };
        tail.context = tail.read_context(offset)?;
        if let Start::Resume(point) = start {
            tail.check(&point)?;
        }
        Ok(tail)
    }

    /// The next piece; once a call failed, its error again.
    fn next_piece(&mut self) -> Result<Option<Piece<'_>>, ReadError> {
        if let Some(error) = self.failure {
            return Err(error);
        }
        let found = self
            .read_on()
            .inspect_err(|error| self.failure = Some(*error))?;
        let Some(found) = found else {
            return Ok(None);
        };
        Ok(Some(match found {
            Found::Lines(end) => Piece::Lines(self.hand_out(end)),
            Found::Oversized(skipped) => Piece::Oversized {
                offset: skipped.offset,
                line: skipped.line,
            },
        }))
    }

    fn resume_point(&self) -> ResumePoint {
        let hash = |bytes: &[u8]| (self.offset > 0).then(|| xxh3(bytes));
        ResumePoint {
            offset: self.offset,
            lines: self.lines,
            anchor_hash: hash(&self.context.window),
            head_hash: hash(&self.context.head),
        }
    }

    /// Checks the hashes of a resume point against the bytes before it: the anchor
    /// first, then the head hash where one was kept.
    fn check(&self, point: &ResumePoint) -> Result<(), ReadError> {
        if point.offset == 0 {
            return Ok(());
        }
        let anchor = point
            .anchor_hash
            .ok_or(ReadError::Rewritten(RewriteReason::MissingAnchor))?;
        if xxh3(&self.context.window) != anchor {
            return Err(ReadError::Rewritten(RewriteReason::AnchorMismatch));
        }
        if point
            .head_hash
            .is_some_and(|head| xxh3(&self.context.head) != head)
        {
            return Err(ReadError::Rewritten(RewriteReason::HeadMismatch));
        }
        Ok(())
    }

    /// Nothing left to read, and no line feed in the bytes read but not yet scanned:
    /// past a skipped line, they may hold only an unfinished last line.
    fn at_end(&self) -> bool {
        let unscanned = self.buf.get(self.unscanned..).unwrap_or_default();
        self.failure.is_none() && self.pos >= self.len && !unscanned.contains(&LINE_FEED)
    }

    /// Reads on until a piece is found or the length at opening is reached.
    fn read_on(&mut self) -> Result<Option<Found>, ReadError> {
        self.drop_handed_out();
        loop {
            if let Some(skipped) = self.skipping {
                if let Some(end) = self.first_line_end() {
                    self.end_skip(end)?;
                    return Ok(Some(Found::Oversized(skipped)));
                }
                self.buf.clear();
                self.unscanned = 0;
            } else if let Some(end) = self.last_line_end() {
                return Ok(Some(Found::Lines(end)));
            } else if self.buf.len().saturating_sub(self.start) >= self.limits.max_line {
                self.start_skip();
            }
            if self.pos >= self.len {
                return Ok(None);
            }
            self.fill()?;
        }
    }

    /// Drops what the last piece handed out, and gives back the memory a long line
    /// left behind.
    fn drop_handed_out(&mut self) {
        self.buf.drain(..self.start);
        self.unscanned = self.unscanned.saturating_sub(self.start);
        self.start = 0;
        self.shrink();
    }

    fn shrink(&mut self) {
        if self.buf.capacity() > self.limits.large_buffer {
            self.buf.shrink_to(self.limits.shrunk_buffer);
        }
    }

    /// Index just past the last line feed of the unscanned bytes.
    fn last_line_end(&mut self) -> Option<usize> {
        let found = self.buf[self.unscanned..]
            .iter()
            .rposition(|byte| *byte == LINE_FEED)
            .map(|index| self.unscanned + index + 1);
        self.unscanned = self.buf.len();
        found
    }

    /// Index just past the first line feed of the unscanned bytes.
    fn first_line_end(&mut self) -> Option<usize> {
        let found = self.buf[self.unscanned..]
            .iter()
            .position(|byte| *byte == LINE_FEED)
            .map(|index| self.unscanned + index + 1);
        self.unscanned = self.buf.len();
        found
    }

    /// Hands out the unconsumed bytes up to `end` and moves the resume point past them.
    fn hand_out(&mut self, end: usize) -> Chunk<'_> {
        let begin = self.start;
        let bytes = &self.buf[begin..end];
        let chunk = (self.offset, self.lines.saturating_add(FIRST_LINE));
        let line_feeds = bytes.iter().filter(|byte| **byte == LINE_FEED).count();
        self.offset = self.offset.saturating_add(widen(bytes.len()));
        self.lines = self.lines.saturating_add(widen(line_feeds));
        self.context.remember(bytes);
        self.start = end;
        Chunk {
            bytes,
            offset: chunk.0,
            first_line: chunk.1,
        }
    }

    /// Starts skipping the line at the resume point, which has no line feed within
    /// the limit. It is consumed only once its line feed is found.
    fn start_skip(&mut self) {
        self.skipping = Some(Skipped {
            offset: self.offset,
            line: self.lines.saturating_add(FIRST_LINE),
        });
        self.buf.clear();
        self.start = 0;
        self.unscanned = 0;
        self.shrink();
    }

    /// Moves the resume point past the skipped line, whose line feed ends just before
    /// `end` in the buffer. The hashed bytes before the line stay the ones handed out;
    /// of the line, which was never handed out, the bytes that fall in the head and in
    /// the window are read from the source again. They are read first, so a failed read
    /// leaves the resume point where it was.
    fn end_skip(&mut self, end: usize) -> Result<(), ReadError> {
        let offset = self
            .pos
            .saturating_sub(widen(self.buf.len().saturating_sub(end)));
        let line = narrow(offset.saturating_sub(self.offset));
        // While the head lacks bytes, it ends at the resume point, where the line starts.
        let first = self.read_at(
            widen(self.context.head.len()),
            self.context.head_room().min(line),
        )?;
        let last_len = line.min(ANCHOR_WINDOW);
        let last = self.read_at(offset.saturating_sub(widen(last_len)), last_len)?;
        self.seek_back()?;
        self.context.extend_head(&first);
        self.context.slide_window(&last);
        self.offset = offset;
        self.lines = self.lines.saturating_add(1);
        self.start = end;
        self.unscanned = end;
        self.skipping = None;
        Ok(())
    }

    /// Reads the next block, no further than the length at opening, and while a line
    /// is kept no further than the line limit allows. A read that would not move on,
    /// or would hold more than the line limit, is refused instead of looped on or
    /// grown.
    fn fill(&mut self) -> Result<(), ReadError> {
        let held = self.buf.len().saturating_sub(self.start);
        let room = if self.skipping.is_some() {
            self.limits.max_line
        } else {
            self.limits.max_line.saturating_sub(held)
        };
        let remaining = narrow(self.len.saturating_sub(self.pos));
        let wanted = self.limits.read_block.min(room).min(remaining);
        if wanted == 0 || held.saturating_add(wanted) > self.limits.max_line {
            return Err(STALLED);
        }
        let filled = self.buf.len();
        self.buf.resize(filled.saturating_add(wanted), 0);
        if let Err(error) = self.reader.read_exact(&mut self.buf[filled..]) {
            self.buf.truncate(filled);
            return Err(ReadError::Io(error.kind()));
        }
        self.pos = self.pos.saturating_add(widen(wanted));
        Ok(())
    }

    /// Reads the bytes the hashes of a resume point at `offset` are taken of from the
    /// source, then goes back to where reading goes on.
    fn read_context(&mut self, offset: u64) -> Result<Context, ReadError> {
        let size = narrow(offset).min(ANCHOR_WINDOW);
        let window = self.read_at(offset.saturating_sub(widen(size)), size)?;
        let head = if offset <= widen(HEAD_WINDOW) {
            window.clone()
        } else {
            self.read_at(0, HEAD_WINDOW)?
        };
        self.seek_back()?;
        Ok(Context { window, head })
    }

    /// Goes back to where reading goes on, after the hashed bytes were read.
    fn seek_back(&mut self) -> Result<(), ReadError> {
        self.reader
            .seek(SeekFrom::Start(self.pos))
            .map(|_| ())
            .map_err(|error| ReadError::Io(error.kind()))
    }

    fn read_at(&mut self, offset: u64, len: usize) -> Result<Vec<u8>, ReadError> {
        let mut bytes = vec![0; len];
        self.reader
            .seek(SeekFrom::Start(offset))
            .and_then(|_| self.reader.read_exact(&mut bytes))
            .map_err(|error| ReadError::Io(error.kind()))?;
        Ok(bytes)
    }
}

/// A byte count as a file offset: `usize` is at most 64 bits wide.
fn widen(count: usize) -> u64 {
    u64::try_from(count).unwrap_or(u64::MAX)
}

/// A file offset as a byte count, capped at the largest one.
fn narrow(offset: u64) -> usize {
    usize::try_from(offset).unwrap_or(usize::MAX)
}
