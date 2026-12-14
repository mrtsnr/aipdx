//! Tests of the transcript reader: the reading rules on in-memory bytes on every
//! platform, the opening through the gate on synthetic files in temporary directories.

use std::io::{self, Cursor, Read, Seek, SeekFrom};

use super::{
    AppendReader, FileState, Limits, MAX_LINE_BYTES, Piece, ReadError, ResumePoint, RewriteReason,
    Start, Tail,
};
use crate::index::hash::xxh3;
use crate::safefs::SafeFsError;
use crate::transcript::{FIRST_LINE, Lines};

/// Sizes of the windows the index keeps hashes of: the bytes just before a resume
/// point, and the first bytes of a file. Written out here, not taken from the reader,
/// so that a change of either size fails the tests.
const ANCHOR: usize = 4096;
const HEAD: usize = 4096;
/// Longest line the reader hands out, written out for the same reason.
const LINE_LIMIT: usize = 64 * 1024 * 1024;
/// A line length past several read blocks of 1 MiB and far below the line limit.
const SEVERAL_BLOCKS: usize = 3 * 1024 * 1024;
/// Limits small enough to cross every one of them with a few hundred bytes.
const SMALL: Limits = Limits {
    max_line: 64,
    read_block: 16,
    large_buffer: 40,
    shrunk_buffer: 16,
};
/// Limits that keep the lines of [`long_file`] and read them in many pieces.
const MEDIUM: Limits = Limits {
    max_line: 128,
    read_block: 100,
    large_buffer: 1024,
    shrunk_buffer: 512,
};
/// Limits whose line limit is past both hashed windows, as the default one is, and
/// still small: every skipped line is longer than the windows.
const PAST_THE_WINDOWS: Limits = Limits {
    max_line: 4200,
    read_block: 1000,
    large_buffer: 16384,
    shrunk_buffer: 4096,
};
/// Lengths of skipped lines over [`PAST_THE_WINDOWS`], one shorter and one longer
/// than both windows together.
const LONGER_THAN_THE_WINDOWS: [usize; 2] = [5000, 9000];
/// Lines in [`long_file`]: past the head window and two anchor windows.
const LONG_FILE_LINES: usize = 300;
/// A line number in the middle of a file, for a resume point read elsewhere.
const LINES_BEFORE: u64 = 10;
/// The kind of the read errors the failing sources below make up.
const INJECTED: io::ErrorKind = io::ErrorKind::TimedOut;
/// Most bytes a failing source hands out per read, so that a failed read can leave
/// it part of the way into a block.
const SHORT_READ: usize = 3;
/// A byte of the first line of [`long_file`], changed in place while a pass goes on.
const CHANGED_BYTE: usize = 5;
/// More seeks than a reader makes over the bytes of the seek failure tests: a bound
/// for their loops.
const MOST_SEEKS: usize = 16;
/// Lines after the skipped line in the second seek failure test: their bytes are
/// several read blocks of [`SMALL`].
const TAIL_LINES: usize = 40;

/// A piece, owned and comparable.
#[derive(Debug, PartialEq, Eq)]
enum Seen {
    Lines {
        offset: u64,
        first_line: u64,
        bytes: Vec<u8>,
    },
    Oversized {
        offset: u64,
        line: u64,
    },
}

fn seen(piece: Piece<'_>) -> Seen {
    match piece {
        Piece::Lines(chunk) => Seen::Lines {
            offset: chunk.offset,
            first_line: chunk.first_line,
            bytes: chunk.bytes.to_vec(),
        },
        Piece::Oversized { offset, line } => Seen::Oversized { offset, line },
    }
}

fn lines(offset: u64, first_line: u64, bytes: &[u8]) -> Seen {
    Seen::Lines {
        offset,
        first_line,
        bytes: bytes.to_vec(),
    }
}

/// A reader over `bytes` whose length at opening is `len`.
fn tail_of(
    bytes: &[u8],
    len: usize,
    start: Start,
    limits: Limits,
) -> Result<Tail<Cursor<Vec<u8>>>, ReadError> {
    Tail::new(Cursor::new(bytes.to_vec()), widen(len), start, limits)
}

/// Every piece a reader over all of `bytes` hands out, and where it stops.
fn read_all(bytes: &[u8], start: Start, limits: Limits) -> (Vec<Seen>, ResumePoint) {
    let mut tail = tail_of(bytes, bytes.len(), start, limits).expect("opened");
    let pieces = drain(&mut tail);
    assert!(tail.at_end());
    (pieces, tail.resume_point())
}

/// Every piece a reader hands out until its end. A reader that hands out the same
/// bytes again never ends: the test stops once its resume point passes the length.
fn drain(tail: &mut Tail<Cursor<Vec<u8>>>) -> Vec<Seen> {
    let mut pieces = Vec::new();
    while let Some(piece) = tail.next_piece().expect("read") {
        pieces.push(seen(piece));
        assert!(tail.offset <= tail.len, "past the length: {}", tail.offset);
    }
    pieces
}

/// The bytes of every piece of complete lines, joined.
fn joined(pieces: &[Seen]) -> Vec<u8> {
    pieces
        .iter()
        .flat_map(|piece| match piece {
            Seen::Lines { bytes, .. } => bytes.clone(),
            Seen::Oversized { .. } => Vec::new(),
        })
        .collect()
}

/// A file of short JSON lines that differ from each other.
fn long_file() -> Vec<u8> {
    (0..LONG_FILE_LINES)
        .flat_map(|line| {
            format!("{{\"n\":{line},\"pad\":\"{}\"}}\n", "y".repeat(line % 30)).into_bytes()
        })
        .collect()
}

/// The resume point of the bytes before `offset`, computed independently of the reader.
fn expected_point(bytes: &[u8], offset: usize, lines: u64) -> ResumePoint {
    let has_bytes = offset > 0;
    let anchor = &bytes[offset.saturating_sub(ANCHOR)..offset];
    let head = &bytes[..offset.min(HEAD)];
    ResumePoint {
        offset: widen(offset),
        lines,
        anchor_hash: has_bytes.then(|| xxh3(anchor)),
        head_hash: has_bytes.then(|| xxh3(head)),
    }
}

fn line_count(bytes: &[u8]) -> u64 {
    widen(bytes.iter().filter(|byte| **byte == b'\n').count())
}

fn widen(count: usize) -> u64 {
    u64::try_from(count).expect("fits")
}

fn narrow(offset: u64) -> usize {
    usize::try_from(offset).expect("fits")
}

#[test]
fn partial_last_line_is_not_consumed() {
    let (pieces, point) = read_all(b"a\nb\npar", Start::Beginning, SMALL);
    assert_eq!(pieces, [lines(0, FIRST_LINE, b"a\nb\n")]);
    assert_eq!(point, expected_point(b"a\nb\n", 4, 2));
    let (pieces, point) = read_all(b"a\nb\npartial\n", Start::Resume(point), SMALL);
    assert_eq!(pieces, [lines(4, 3, b"partial\n")]);
    assert_eq!(point, expected_point(b"a\nb\npartial\n", 12, 3));
}

#[test]
fn resume_point_at_the_start_reads_from_the_start() {
    let (_, point) = read_all(b"{\"a\"", Start::Beginning, SMALL);
    let (pieces, _) = read_all(b"{\"a\":1}\n", Start::Resume(point), SMALL);
    assert_eq!(pieces, [lines(0, FIRST_LINE, b"{\"a\":1}\n")]);
}

#[test]
fn file_without_line_feed_consumes_nothing() {
    for bytes in [&b""[..], b"no line feed"] {
        let (pieces, point) = read_all(bytes, Start::Beginning, SMALL);
        assert!(pieces.is_empty(), "{pieces:?}");
        assert_eq!(point, expected_point(bytes, 0, 0));
    }
}

#[test]
fn crlf_lines_keep_their_carriage_returns() {
    let bytes = b"{\"a\":1}\r\n{\"b\":2}\r\n";
    let (pieces, point) = read_all(bytes, Start::Beginning, SMALL);
    assert_eq!(joined(&pieces), bytes);
    assert_eq!(point, expected_point(bytes, bytes.len(), 2));
}

#[test]
fn reading_stops_at_the_length_when_opened() {
    let bytes = b"a\nb\nc\nd\n";
    let mut tail = tail_of(bytes, 4, Start::Beginning, SMALL).expect("opened");
    assert_eq!(drain(&mut tail), [lines(0, FIRST_LINE, b"a\nb\n")]);
    assert!(tail.at_end());
    assert_eq!(tail.resume_point(), expected_point(bytes, 4, 2));
    // Mid-line: the line written after the opening stays for the next pass.
    let mut tail = tail_of(bytes, 5, Start::Beginning, SMALL).expect("opened");
    assert_eq!(drain(&mut tail), [lines(0, FIRST_LINE, b"a\nb\n")]);
}

#[test]
fn every_piece_ends_with_a_line_and_keeps_the_lines_whole() {
    let bytes = long_file();
    let (pieces, point) = read_all(&bytes, Start::Beginning, MEDIUM);
    assert!(pieces.len() > 1, "{}", pieces.len());
    assert_eq!(joined(&pieces), bytes);
    let mut next_line = FIRST_LINE;
    for piece in &pieces {
        let Seen::Lines {
            first_line, bytes, ..
        } = piece
        else {
            panic!("no line is too long: {piece:?}");
        };
        assert_eq!(*first_line, next_line);
        assert_eq!(bytes.last(), Some(&b'\n'));
        let mut framed = Lines::new(bytes, *first_line);
        for line in framed.by_ref() {
            assert_eq!(line.number, next_line);
            next_line += 1;
        }
        assert_eq!(framed.consumed(), bytes.len());
    }
    assert_eq!(point.lines, widen(LONG_FILE_LINES));
}

#[test]
fn anchor_is_the_hash_of_the_4096_bytes_before_the_offset() {
    let bytes = long_file();
    let mut tail = tail_of(&bytes, bytes.len(), Start::Beginning, MEDIUM).expect("opened");
    let mut checked = 0;
    while tail.next_piece().expect("read").is_some() {
        let point = tail.resume_point();
        let offset = narrow(point.offset);
        assert_eq!(
            point,
            expected_point(&bytes, offset, line_count(&bytes[..offset]))
        );
        checked += 1;
    }
    assert!(checked > 1);
    assert_eq!(tail.resume_point().offset, widen(bytes.len()));
    // One piece longer than the window: its last 4096 bytes alone are the anchor.
    let (pieces, point) = read_all(&bytes, Start::Beginning, Limits::DEFAULT);
    assert_eq!(pieces.len(), 1);
    assert_eq!(
        point,
        expected_point(&bytes, bytes.len(), widen(LONG_FILE_LINES))
    );
}

#[test]
fn small_file_has_the_same_anchor_and_head() {
    let (_, point) = read_all(b"{\"a\":1}\n", Start::Beginning, SMALL);
    assert_eq!(point.anchor_hash, Some(xxh3(b"{\"a\":1}\n")));
    assert_eq!(point.head_hash, point.anchor_hash);
}

#[test]
fn resume_point_one_byte_in_keeps_its_hashes() {
    let (pieces, point) = read_all(b"\n", Start::Beginning, SMALL);
    assert_eq!(pieces, [lines(0, FIRST_LINE, b"\n")]);
    assert_eq!(point, expected_point(b"\n", 1, 1));
    let (pieces, _) = read_all(b"\n{\"a\":1}\n", Start::Resume(point), SMALL);
    assert_eq!(pieces, [lines(1, 2, b"{\"a\":1}\n")]);
}

#[test]
fn head_is_fixed_once_the_offset_passes_4096() {
    let bytes = long_file();
    let mut tail = tail_of(&bytes, bytes.len(), Start::Beginning, MEDIUM).expect("opened");
    let mut heads_past_the_window = Vec::new();
    while tail.next_piece().expect("read").is_some() {
        let point = tail.resume_point();
        assert!(
            point.offset <= tail.len,
            "past the length: {}",
            point.offset
        );
        if narrow(point.offset) >= HEAD {
            heads_past_the_window.push(point.head_hash);
        }
    }
    assert!(heads_past_the_window.len() > 1);
    let head = Some(xxh3(&bytes[..HEAD]));
    assert!(heads_past_the_window.iter().all(|seen| *seen == head));
}

#[test]
fn append_resumes_where_the_anchor_matches() {
    let appended = b"{\"later\":1}\n{\"later\":2}\n";
    for before in [b"{\"a\":1}\n".to_vec(), long_file()] {
        let (_, point) = read_all(&before, Start::Beginning, MEDIUM);
        let grown = [&before[..], appended].concat();
        let (pieces, resumed) = read_all(&grown, Start::Resume(point), MEDIUM);
        let Seen::Lines {
            offset, first_line, ..
        } = pieces[0]
        else {
            panic!("no line is too long: {pieces:?}");
        };
        assert_eq!((offset, first_line), (point.offset, point.lines + 1));
        assert_eq!(joined(&pieces), appended);
        assert_eq!(
            resumed,
            expected_point(&grown, grown.len(), point.lines + 2)
        );
    }
}

/// Opens `bytes` with byte `index` changed at the resume point of the unchanged bytes.
fn resume_changed(bytes: &[u8], point: ResumePoint, index: usize) -> Result<(), ReadError> {
    let mut changed = bytes.to_vec();
    changed[index] ^= 1;
    tail_of(&changed, changed.len(), Start::Resume(point), MEDIUM).map(|_| ())
}

#[test]
fn changed_byte_before_the_offset_is_a_rewrite() {
    let bytes = long_file();
    let (_, point) = read_all(&bytes, Start::Beginning, MEDIUM);
    let offset = narrow(point.offset);
    assert!(offset > HEAD + ANCHOR);
    let mismatch = Err(ReadError::Rewritten(RewriteReason::AnchorMismatch));
    for index in [offset - 1, offset - ANCHOR] {
        assert_eq!(resume_changed(&bytes, point, index), mismatch, "{index}");
    }
    // Between the head and the anchor window nothing is checked.
    assert_eq!(resume_changed(&bytes, point, offset - ANCHOR - 1), Ok(()));
    let small = b"{\"a\":1}\n{\"b\":2}\n";
    let (_, point) = read_all(small, Start::Beginning, SMALL);
    assert_eq!(resume_changed(small, point, 0), mismatch);
}

#[test]
fn changed_first_byte_of_a_long_file_is_a_head_mismatch() {
    let bytes = long_file();
    let (_, point) = read_all(&bytes, Start::Beginning, MEDIUM);
    let mismatch = Err(ReadError::Rewritten(RewriteReason::HeadMismatch));
    for index in [0, HEAD - 1] {
        assert_eq!(resume_changed(&bytes, point, index), mismatch, "{index}");
    }
    assert_eq!(resume_changed(&bytes, point, HEAD), Ok(()));
}

#[test]
fn resume_point_without_a_head_hash_is_checked_by_its_anchor() {
    let bytes = long_file();
    let (_, point) = read_all(&bytes, Start::Beginning, MEDIUM);
    let without_head = ResumePoint {
        head_hash: None,
        ..point
    };
    assert_eq!(resume_changed(&bytes, without_head, 0), Ok(()));
    let (_, resumed) = read_all(&bytes, Start::Resume(without_head), MEDIUM);
    assert_eq!(resumed, point);
}

#[test]
fn resume_point_without_an_anchor_is_a_rewrite() {
    let (_, point) = read_all(b"a\n", Start::Beginning, SMALL);
    let without_anchor = ResumePoint {
        anchor_hash: None,
        ..point
    };
    let opened = tail_of(b"a\nb\n", 4, Start::Resume(without_anchor), SMALL);
    assert_eq!(
        opened.err(),
        Some(ReadError::Rewritten(RewriteReason::MissingAnchor))
    );
}

#[test]
fn file_shorter_than_the_resume_point_is_a_rewrite() {
    let (_, point) = read_all(b"a\nb\n", Start::Beginning, SMALL);
    let opened = tail_of(b"a\n", 2, Start::Resume(point), SMALL);
    assert_eq!(
        opened.err(),
        Some(ReadError::Rewritten(RewriteReason::Shrunk))
    );
    let (pieces, same) = read_all(b"a\nb\n", Start::Resume(point), SMALL);
    assert_eq!((pieces, same), (Vec::new(), point));
}

#[test]
fn file_one_byte_shorter_than_the_resume_point_is_a_rewrite() {
    let (_, point) = read_all(b"a\nb\n", Start::Beginning, SMALL);
    let opened = tail_of(b"a\nb", 3, Start::Resume(point), SMALL);
    assert_eq!(
        opened.err(),
        Some(ReadError::Rewritten(RewriteReason::Shrunk))
    );
}

#[test]
fn oversized_line_is_skipped_and_reported() {
    let long_line = [&[b'x'; 100][..], b"\n"].concat();
    let bytes = [&b"a\n"[..], &long_line, b"b\n"].concat();
    let (pieces, point) = read_all(&bytes, Start::Beginning, SMALL);
    assert_eq!(
        pieces,
        [
            lines(0, FIRST_LINE, b"a\n"),
            Seen::Oversized { offset: 2, line: 2 },
            lines(103, 3, b"b\n"),
        ]
    );
    // The skipped bytes are part of the hashed bytes before the resume point.
    assert_eq!(point, expected_point(&bytes, bytes.len(), 3));
}

#[test]
fn line_at_the_limit_is_kept_and_one_byte_more_is_skipped() {
    let at_limit = [&[b'x'; 63][..], b"\n"].concat();
    let (pieces, _) = read_all(&at_limit, Start::Beginning, SMALL);
    assert_eq!(pieces, [lines(0, FIRST_LINE, &at_limit)]);
    let over = [&[b'x'; 64][..], b"\n"].concat();
    let (pieces, point) = read_all(&over, Start::Beginning, SMALL);
    assert_eq!(pieces, [Seen::Oversized { offset: 0, line: 1 }]);
    assert_eq!(point, expected_point(&over, over.len(), 1));
}

#[test]
fn line_at_the_limit_is_kept_with_every_block_size() {
    let at_limit = [vec![b'x'; SMALL.max_line - 1], vec![b'\n']].concat();
    let over = line_over(SMALL);
    for read_block in 1..=SMALL.max_line {
        let limits = Limits {
            read_block,
            ..SMALL
        };
        let (pieces, _) = read_all(&at_limit, Start::Beginning, limits);
        assert_eq!(pieces, [lines(0, FIRST_LINE, &at_limit)], "{read_block}");
        let (pieces, _) = read_all(&over, Start::Beginning, limits);
        assert_eq!(
            pieces,
            [Seen::Oversized { offset: 0, line: 1 }],
            "{read_block}"
        );
    }
}

#[test]
fn line_limit_is_64_mib() {
    assert_eq!(MAX_LINE_BYTES, LINE_LIMIT);
    assert_eq!(Limits::DEFAULT.max_line, LINE_LIMIT);
}

#[test]
fn line_longer_than_a_read_block_is_handed_out_with_the_default_limits() {
    let long_line = [vec![b'x'; SEVERAL_BLOCKS], vec![b'\n']].concat();
    let bytes = [&b"a\n"[..], &long_line, b"b\n"].concat();
    let (pieces, point) = read_all(&bytes, Start::Beginning, Limits::DEFAULT);
    assert!(
        pieces
            .iter()
            .all(|piece| matches!(piece, Seen::Lines { .. })),
        "a line was skipped"
    );
    assert_eq!(joined(&pieces), bytes);
    assert_eq!(point.lines, 3);
}

#[test]
fn oversized_lines_in_a_row_and_lines_after_them_in_one_block() {
    let long_line = [&[b'x'; 70][..], b"\n"].concat();
    let bytes = [&long_line[..], &long_line, b"a\nb\nc"].concat();
    let limits = Limits {
        read_block: 64,
        ..SMALL
    };
    let (pieces, point) = read_all(&bytes, Start::Beginning, limits);
    assert_eq!(
        pieces,
        [
            Seen::Oversized { offset: 0, line: 1 },
            Seen::Oversized {
                offset: 71,
                line: 2
            },
            lines(142, 3, b"a\nb\n"),
        ]
    );
    assert_eq!(point, expected_point(&bytes, 146, 4));
}

#[test]
fn reading_ends_only_after_the_lines_left_behind_a_skipped_line() {
    let bytes = [&[b'x'; 70][..], b"\na\n"].concat();
    let limits = Limits {
        read_block: 64,
        ..SMALL
    };
    let mut tail = tail_of(&bytes, bytes.len(), Start::Beginning, limits).expect("opened");
    assert_eq!(
        tail.next_piece().map(|piece| piece.map(seen)),
        Ok(Some(Seen::Oversized { offset: 0, line: 1 }))
    );
    assert!(!tail.at_end());
    assert_eq!(drain(&mut tail), [lines(71, 2, b"a\n")]);
    assert!(tail.at_end());
}

#[test]
fn reading_ends_with_a_skipped_line_when_only_an_unfinished_line_is_left() {
    let bytes = [&[b'x'; 70][..], b"\nab"].concat();
    let limits = Limits {
        read_block: 64,
        ..SMALL
    };
    let mut tail = tail_of(&bytes, bytes.len(), Start::Beginning, limits).expect("opened");
    assert_eq!(
        tail.next_piece().map(|piece| piece.map(seen)),
        Ok(Some(Seen::Oversized { offset: 0, line: 1 }))
    );
    assert!(tail.at_end());
    assert_eq!(tail.next_piece().map(|piece| piece.map(seen)), Ok(None));
    assert!(tail.at_end());
    assert_eq!(tail.resume_point(), expected_point(&bytes, 71, 1));
}

#[test]
fn oversized_line_without_line_feed_consumes_nothing() {
    let bytes = [&b"a\n"[..], &[b'x'; 100]].concat();
    let (pieces, point) = read_all(&bytes, Start::Beginning, SMALL);
    assert_eq!(pieces, [lines(0, FIRST_LINE, b"a\n")]);
    assert_eq!(point, expected_point(&bytes, 2, 1));
}

/// A line one byte over the line limit of `limits`, its line feed included.
fn line_over(limits: Limits) -> Vec<u8> {
    [vec![b'x'; limits.max_line], vec![b'\n']].concat()
}

/// Reads all of `bytes` and changes byte `index` in place right after the first
/// piece, checking that every later resume point holds the hashes of the bytes
/// handed out, not of the changed ones. Returns the last resume point.
fn read_changed_after_the_first_piece(bytes: &[u8], index: usize) -> ResumePoint {
    let mut tail = tail_of(bytes, bytes.len(), Start::Beginning, MEDIUM).expect("opened");
    assert!(tail.next_piece().expect("read").is_some());
    tail.reader.get_mut()[index] ^= 1;
    while tail.next_piece().expect("read").is_some() {
        let offset = narrow(tail.offset);
        assert!(offset <= bytes.len(), "past the length: {offset}");
        let expected = expected_point(bytes, offset, line_count(&bytes[..offset]));
        assert_eq!(tail.resume_point(), expected, "{offset}");
    }
    assert!(tail.at_end());
    tail.resume_point()
}

#[test]
fn head_changed_in_place_during_a_pass_is_a_head_mismatch_also_after_a_skipped_line() {
    let ordinary = long_file();
    let without_skip = [&ordinary[..], b"z\n"].concat();
    let with_skip = [&ordinary[..], &line_over(MEDIUM), b"z\n"].concat();
    let mismatch = Err(ReadError::Rewritten(RewriteReason::HeadMismatch));
    for bytes in [without_skip, with_skip] {
        // The changed byte is in the head window, outside the last anchor window.
        assert!(bytes.len() > CHANGED_BYTE + ANCHOR);
        let point = read_changed_after_the_first_piece(&bytes, CHANGED_BYTE);
        assert_eq!(point.offset, widen(bytes.len()));
        assert_eq!(resume_changed(&bytes, point, CHANGED_BYTE), mismatch);
    }
}

#[test]
fn skipped_lines_while_the_head_is_short_keep_the_bytes_handed_out() {
    let over = line_over(MEDIUM);
    let mismatch = Err(ReadError::Rewritten(RewriteReason::HeadMismatch));
    // The head and the window both hold bytes handed out before the skipped lines,
    // and the skipped bytes complete them.
    for skipped in [over.clone(), [&over[..], &over].concat()] {
        let bytes = [&b"ab\n"[..], &skipped, &long_file()].concat();
        let point = read_changed_after_the_first_piece(&bytes, 1);
        assert_eq!(resume_changed(&bytes, point, 1), mismatch);
    }
}

#[test]
fn skipped_line_at_the_start_gives_the_head_its_bytes() {
    let bytes = [&line_over(MEDIUM)[..], &long_file()].concat();
    let point = read_changed_after_the_first_piece(&bytes, 0);
    let mismatch = Err(ReadError::Rewritten(RewriteReason::HeadMismatch));
    assert_eq!(resume_changed(&bytes, point, 0), mismatch);
}

/// A line of `len` bytes, its line feed included, whose bytes tell where they are in
/// it: its first and its last bytes differ.
fn varied_line(len: usize) -> Vec<u8> {
    let mut line: Vec<u8> = (0_u32..)
        .flat_map(|n| format!("{n:07},").into_bytes())
        .take(len - 1)
        .collect();
    line.push(b'\n');
    line
}

#[test]
fn skipped_line_longer_than_the_windows_hashes_its_first_and_last_bytes() {
    for len in LONGER_THAN_THE_WINDOWS {
        let line = varied_line(len);
        // A head short of its window when the line starts, and one already complete.
        for before in [b"ab\n".to_vec(), long_file()] {
            let bytes = [&before[..], &line, b"z\n"].concat();
            let mut tail =
                tail_of(&bytes, bytes.len(), Start::Beginning, PAST_THE_WINDOWS).expect("opened");
            let mut skipped = Vec::new();
            while let Some(piece) = tail.next_piece().expect("read") {
                if let Piece::Oversized { offset, line } = piece {
                    skipped.push((offset, line));
                }
                let offset = narrow(tail.offset);
                assert!(offset <= bytes.len(), "past the length: {offset}");
                let expected = expected_point(&bytes, offset, line_count(&bytes[..offset]));
                assert_eq!(tail.resume_point(), expected, "{len} {offset}");
            }
            let line_number = line_count(&before) + FIRST_LINE;
            assert_eq!(skipped, [(widen(before.len()), line_number)], "{len}");
            assert_eq!(narrow(tail.offset), bytes.len());
        }
    }
}

#[test]
fn line_far_over_the_limit_is_skipped_without_being_held() {
    let bytes = [&b"a\n"[..], &[b'x'; 300], b"\nb\n"].concat();
    let mut tail = tail_of(&bytes, bytes.len(), Start::Beginning, SMALL).expect("opened");
    let mut pieces = Vec::new();
    while let Some(piece) = tail.next_piece().expect("read") {
        pieces.push(seen(piece));
        let held = tail.buf.len();
        assert!(held <= SMALL.max_line && tail.offset <= tail.len, "{held}");
    }
    assert_eq!(
        pieces,
        [
            lines(0, FIRST_LINE, b"a\n"),
            Seen::Oversized { offset: 2, line: 2 },
            lines(303, 3, b"b\n"),
        ]
    );
}

#[test]
fn chunks_number_lines_from_the_resume_point() {
    let before = b"a\nb\n";
    let (_, point) = read_all(before, Start::Beginning, SMALL);
    let point = ResumePoint {
        lines: LINES_BEFORE,
        ..point
    };
    let grown = b"a\nb\nc\nd\n";
    let (pieces, resumed) = read_all(grown, Start::Resume(point), SMALL);
    assert_eq!(pieces, [lines(4, LINES_BEFORE + 1, b"c\nd\n")]);
    assert_eq!(resumed.lines, LINES_BEFORE + 2);
}

#[test]
fn buffer_shrinks_after_a_large_line() {
    let large_line = [&[b'x'; 60][..], b"\n"].concat();
    let bytes = [&large_line[..], b"abc\n"].concat();
    let mut tail = tail_of(&bytes, bytes.len(), Start::Beginning, SMALL).expect("opened");
    assert_eq!(
        tail.next_piece().map(|piece| piece.map(seen)),
        Ok(Some(lines(0, FIRST_LINE, &large_line)))
    );
    assert!(tail.buf.capacity() > SMALL.large_buffer);
    assert!(tail.next_piece().expect("read").is_some());
    assert!(
        tail.buf.capacity() <= SMALL.large_buffer,
        "{}",
        tail.buf.capacity()
    );
}

#[test]
fn file_shorter_than_its_length_at_opening_is_an_error() {
    let mut tail = tail_of(b"a\nb", 10, Start::Beginning, SMALL).expect("opened");
    let error = tail.next_piece().map(|piece| piece.map(seen));
    assert_eq!(error, Err(ReadError::Io(io::ErrorKind::UnexpectedEof)));
}

/// A source whose seeks back fail, as the reading of the hashed bytes after a
/// skipped line does.
struct NoSeekBack(Cursor<Vec<u8>>);

impl Read for NoSeekBack {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.0.read(buf)
    }
}

impl Seek for NoSeekBack {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        match to {
            SeekFrom::Start(offset) if offset < self.0.position() => Err(INJECTED.into()),
            _ => self.0.seek(to),
        }
    }
}

/// A source cut short to `len` bytes when it is first sought back, as a file that
/// shrinks while a skipped line is read.
struct ShrinksOnSeekBack {
    bytes: Cursor<Vec<u8>>,
    len: usize,
}

impl Read for ShrinksOnSeekBack {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.bytes.read(buf)
    }
}

impl Seek for ShrinksOnSeekBack {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        if matches!(to, SeekFrom::Start(offset) if offset < self.bytes.position()) {
            self.bytes.get_mut().truncate(self.len);
        }
        self.bytes.seek(to)
    }
}

#[test]
fn file_shorter_than_the_head_after_a_skipped_line_is_an_error() {
    let bytes = [&b"ab\n"[..], &line_over(SMALL), b"c\n"].concat();
    let source = ShrinksOnSeekBack {
        bytes: Cursor::new(bytes.clone()),
        len: 2,
    };
    let mut tail = Tail::new(source, widen(bytes.len()), Start::Beginning, SMALL).expect("opened");
    assert_eq!(
        tail.next_piece().map(|piece| piece.map(seen)),
        Ok(Some(lines(0, FIRST_LINE, b"ab\n")))
    );
    let before = tail.resume_point();
    // The file is now shorter than the head handed out.
    let failed = Err(ReadError::Io(io::ErrorKind::UnexpectedEof));
    assert_eq!(tail.next_piece().map(|piece| piece.map(seen)), failed);
    assert_eq!(tail.resume_point(), before);
    assert!(!tail.at_end());
    assert_eq!(tail.next_piece().map(|piece| piece.map(seen)), failed);
}

/// A source that fails its `fail_at`-th read, after short reads.
struct Failing {
    bytes: Cursor<Vec<u8>>,
    reads: usize,
    fail_at: usize,
}

impl Read for Failing {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.reads += 1;
        if self.reads == self.fail_at {
            return Err(INJECTED.into());
        }
        let short = buf.len().min(SHORT_READ);
        self.bytes.read(&mut buf[..short])
    }
}

impl Seek for Failing {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        self.bytes.seek(to)
    }
}

#[test]
fn failed_read_after_a_skipped_line_keeps_the_resume_point() {
    let bytes = [&b"a\n"[..], &[b'x'; 100], b"\n"].concat();
    let source = NoSeekBack(Cursor::new(bytes.clone()));
    let mut tail = Tail::new(source, widen(bytes.len()), Start::Beginning, SMALL).expect("opened");
    assert_eq!(
        tail.next_piece().map(|piece| piece.map(seen)),
        Ok(Some(lines(0, FIRST_LINE, b"a\n")))
    );
    let before = tail.resume_point();
    assert_eq!(before, expected_point(&bytes, 2, 1));
    // The skipped line is read up to the end, then its hashed bytes cannot be.
    let failed = Err(ReadError::Io(INJECTED));
    assert_eq!(tail.next_piece().map(|piece| piece.map(seen)), failed);
    assert_eq!(tail.resume_point(), before);
    assert!(!tail.at_end());
    assert_eq!(tail.next_piece().map(|piece| piece.map(seen)), failed);
    let (pieces, point) = read_all(&bytes, Start::Resume(before), SMALL);
    assert_eq!(pieces, [Seen::Oversized { offset: 2, line: 2 }]);
    assert_eq!(point, expected_point(&bytes, bytes.len(), 2));
}

#[test]
fn failed_read_is_final_and_the_next_pass_reads_the_rest() {
    let bytes = [
        &b"a\n"[..],
        &[b'x'; 100],
        b"\nbc\n",
        &[b'y'; 70],
        b"\nd\ntail",
    ]
    .concat();
    let mut tail = tail_of(&bytes, bytes.len(), Start::Beginning, SMALL).expect("opened");
    let mut points = vec![tail.resume_point()];
    let mut all = Vec::new();
    while let Some(piece) = tail.next_piece().expect("read") {
        all.push(seen(piece));
        points.push(tail.resume_point());
        assert!(tail.offset <= tail.len, "past the length: {}", tail.offset);
    }
    let mut failures = 0;
    for fail_at in 1.. {
        let source = Failing {
            bytes: Cursor::new(bytes.clone()),
            reads: 0,
            fail_at,
        };
        let mut tail =
            Tail::new(source, widen(bytes.len()), Start::Beginning, SMALL).expect("opened");
        let mut before = Vec::new();
        let error = loop {
            match tail.next_piece() {
                Ok(Some(piece)) => before.push(seen(piece)),
                Ok(None) => break None,
                Err(error) => break Some(error),
            }
            assert!(before.len() <= all.len(), "{fail_at}");
        };
        let Some(error) = error else {
            break;
        };
        failures += 1;
        assert_eq!(error, ReadError::Io(INJECTED), "{fail_at}");
        let again = tail.next_piece().map(|piece| piece.map(seen));
        assert_eq!(again, Err(error), "{fail_at}");
        assert!(!tail.at_end(), "{fail_at}");
        assert_eq!(before, all[..before.len()], "{fail_at}");
        let point = tail.resume_point();
        assert_eq!(point, points[before.len()], "{fail_at}");
        let (rest, _) = read_all(&bytes, Start::Resume(point), SMALL);
        assert_eq!(rest, all[before.len()..], "{fail_at}");
    }
    assert!(failures > all.len(), "{failures}");
}

#[test]
fn reader_that_cannot_move_on_fails_instead_of_looping() {
    for limits in [
        Limits {
            read_block: 0,
            ..SMALL
        },
        Limits {
            max_line: 0,
            ..SMALL
        },
    ] {
        let mut tail = tail_of(b"a\n", 2, Start::Beginning, limits).expect("opened");
        let stalled = Err(ReadError::Io(io::ErrorKind::Other));
        assert_eq!(tail.next_piece().map(|piece| piece.map(seen)), stalled);
    }
}

#[test]
fn gate_refusals_map_to_read_errors() {
    let cases = [
        (SafeFsError::NotFound, ReadError::Gone),
        (SafeFsError::Changed, ReadError::Changed),
        (SafeFsError::Unsupported, ReadError::Unsupported),
        (
            SafeFsError::MultipleLinks,
            ReadError::Refused(SafeFsError::MultipleLinks),
        ),
        (
            SafeFsError::TooLarge,
            ReadError::Refused(SafeFsError::TooLarge),
        ),
        (SafeFsError::Denied, ReadError::Refused(SafeFsError::Denied)),
        (
            SafeFsError::PermissionDenied,
            ReadError::Refused(SafeFsError::PermissionDenied),
        ),
    ];
    for (gate, read) in cases {
        assert_eq!(ReadError::from(gate), read);
    }
}

#[test]
fn debug_output_shows_no_transcript_bytes() {
    let mut tail = tail_of(b"secret\n", 7, Start::Beginning, SMALL).expect("opened");
    let piece = tail.next_piece().expect("read").expect("a piece");
    let shown = format!("{piece:?}");
    assert!(
        !shown.contains("secret") && !shown.contains("115"),
        "{shown}"
    );
    assert!(shown.contains("len: 7"), "{shown}");
}

#[test]
fn reader_types_are_send_and_sync() {
    fn send<T: Send>() {}
    fn send_and_sync<T: Send + Sync>() {}
    send::<AppendReader>();
    send_and_sync::<ResumePoint>();
    send_and_sync::<Start>();
    send_and_sync::<FileState>();
    send_and_sync::<ReadError>();
}

/// A source whose `fail_at`-th seek since the count was last reset fails; 0 fails none.
struct FailingSeek {
    bytes: Cursor<Vec<u8>>,
    seeks: usize,
    fail_at: usize,
}

impl Read for FailingSeek {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.bytes.read(buf)
    }
}

impl Seek for FailingSeek {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        self.seeks += 1;
        if self.seeks == self.fail_at {
            return Err(INJECTED.into());
        }
        self.bytes.seek(to)
    }
}

#[test]
fn failed_seek_after_a_skipped_line_keeps_the_resume_point() {
    // Shorter than both windows: the skipped line goes into the head and the window.
    // The lines after it come in the read that finds its line feed.
    let all = read_with_each_seek_failing(b"a\n", b"b\nc\n");
    assert_eq!(
        all,
        [
            lines(0, FIRST_LINE, b"a\n"),
            Seen::Oversized { offset: 2, line: 2 },
            lines(67, 3, b"b\nc\n"),
        ]
    );
}

#[test]
fn failed_seek_after_a_skipped_line_keeps_the_resume_point_with_more_left_to_read() {
    // The read that finds the line feed of the skipped line holds less than a read
    // block of the lines after it: the rest is read from the source after the seek
    // back. Each line differs from the others, so bytes read from the wrong place
    // never look right.
    let after: Vec<u8> = (0..TAIL_LINES)
        .flat_map(|line| format!("{line}\n").into_bytes())
        .collect();
    assert!(after.len() > SMALL.read_block, "{}", after.len());
    read_with_each_seek_failing(b"a\n", &after);
}

/// Reads `before`, a line over the line limit of [`SMALL`] and `after`, once over a
/// source whose first seek after opening fails, once over one whose second fails,
/// and so on. Ending the skipped line seeks to read its bytes in the hashed windows
/// and to go back to where reading goes on; how many seeks it takes is open. Each
/// run either fails for good with the resume point of the pieces it handed out, from
/// which a later pass reads the rest, or reads to the end as a reader that never
/// fails does; at least one run fails, and a run with no failure comes within
/// [`MOST_SEEKS`]. Returns the pieces of a reader that never fails.
fn read_with_each_seek_failing(before: &[u8], after: &[u8]) -> Vec<Seen> {
    let bytes = [before, &line_over(SMALL), after].concat();
    let mut tail = tail_of(&bytes, bytes.len(), Start::Beginning, SMALL).expect("opened");
    let mut points = vec![tail.resume_point()];
    let mut all = Vec::new();
    while let Some(piece) = tail.next_piece().expect("read") {
        all.push(seen(piece));
        points.push(tail.resume_point());
    }
    let skipped = Seen::Oversized {
        offset: widen(before.len()),
        line: line_count(before) + FIRST_LINE,
    };
    assert!(all.contains(&skipped), "{all:?}");
    assert_eq!(joined(&all), [before, after].concat());
    let end = expected_point(&bytes, bytes.len(), line_count(&bytes));
    assert_eq!(points.last(), Some(&end));
    let mut failed = Vec::new();
    for fail_at in 1..=MOST_SEEKS {
        let (tail, pieces, error) = read_failing_at(&bytes, fail_at, all.len());
        let point = tail.resume_point();
        let Some(error) = error else {
            assert_eq!(pieces, all, "{fail_at}");
            assert!(tail.at_end(), "{fail_at}");
            assert_eq!(point, end, "{fail_at}");
            break;
        };
        failed.push(fail_at);
        assert_eq!(error, ReadError::Io(INJECTED), "{fail_at}");
        assert!(!tail.at_end(), "{fail_at}");
        assert_eq!(pieces, all[..pieces.len()], "{fail_at}");
        assert_eq!(point, points[pieces.len()], "{fail_at}");
        let (rest, _) = read_all(&bytes, Start::Resume(point), SMALL);
        assert_eq!(rest, all[pieces.len()..], "{fail_at}");
    }
    assert!(
        !failed.is_empty() && failed.len() < MOST_SEEKS,
        "{failed:?}"
    );
    all
}

/// Reads `bytes` over a source whose `fail_at`-th seek after opening fails, up to the
/// end or the first error, which a later call must return again. Panics past `most`
/// pieces, the count a reader that never fails hands out.
fn read_failing_at(
    bytes: &[u8],
    fail_at: usize,
    most: usize,
) -> (Tail<FailingSeek>, Vec<Seen>, Option<ReadError>) {
    let source = FailingSeek {
        bytes: Cursor::new(bytes.to_vec()),
        seeks: 0,
        fail_at: 0,
    };
    let mut tail = Tail::new(source, widen(bytes.len()), Start::Beginning, SMALL).expect("opened");
    // Only the seeks after opening count.
    tail.reader.seeks = 0;
    tail.reader.fail_at = fail_at;
    let mut pieces = Vec::new();
    let error = loop {
        match tail.next_piece() {
            Ok(Some(piece)) => pieces.push(seen(piece)),
            Ok(None) => break None,
            Err(error) => break Some(error),
        }
        assert!(pieces.len() <= most, "{fail_at}");
    };
    if let Some(error) = error {
        let again = tail.next_piece().map(|piece| piece.map(seen));
        assert_eq!(again, Err(error), "{fail_at}");
    }
    (tail, pieces, error)
}

#[test]
fn failed_seek_when_opening_past_the_head_is_an_error() {
    // Opening at a resume point past the head window reads the window before it and
    // the head, then seeks back to the resume point, where reading goes on.
    let before = long_file();
    assert!(before.len() > HEAD, "{}", before.len());
    let (_, point) = read_all(&before, Start::Beginning, MEDIUM);
    let later = b"{\"later\":1}\n{\"later\":2}\n";
    let bytes = [&before[..], later].concat();
    let (rest, end) = read_all(&bytes, Start::Resume(point), MEDIUM);
    assert_eq!(joined(&rest), later);
    let mut failed = Vec::new();
    for fail_at in 1..=MOST_SEEKS {
        let source = FailingSeek {
            bytes: Cursor::new(bytes.clone()),
            seeks: 0,
            fail_at,
        };
        let mut tail = match Tail::new(source, widen(bytes.len()), Start::Resume(point), MEDIUM) {
            Ok(tail) => tail,
            Err(error) => {
                assert_eq!(error, ReadError::Io(INJECTED), "{fail_at}");
                failed.push(fail_at);
                continue;
            }
        };
        let mut pieces = Vec::new();
        while let Some(piece) = tail.next_piece().expect("read") {
            pieces.push(seen(piece));
            assert!(pieces.len() <= rest.len(), "{fail_at}");
        }
        assert_eq!(pieces, rest, "{fail_at}");
        assert!(tail.at_end(), "{fail_at}");
        assert_eq!(tail.resume_point(), end, "{fail_at}");
        break;
    }
    // Each seek of the opening failed in a run above; the first run that opened read
    // the rest as a reader that never fails does.
    assert!(
        !failed.is_empty() && failed.len() < MOST_SEEKS,
        "{failed:?}"
    );
}

#[cfg(unix)]
mod on_disk {
    use std::fs::{self, OpenOptions};
    use std::io::Write;
    use std::path::{Path, PathBuf};

    use super::super::super::tests::{Home, PROJECT, SESSION, write};
    use super::super::super::{DiscoveredFile, RootState, ScanRoot, discover};
    use super::super::{AppendReader, ReadError, Start};
    use super::{Seen, lines, seen};
    use crate::safefs::{SafeFs, SafeFsError};
    use crate::transcript::FIRST_LINE;

    /// The gate over the default root of `home` and the one transcript it holds.
    fn discovered(home: &Home) -> (SafeFs, DiscoveredFile) {
        let roots: Vec<ScanRoot> = home
            .resolve(None)
            .into_iter()
            .filter_map(|report| match report.state {
                RootState::Accepted(root) => Some(root),
                _ => None,
            })
            .zip(0..)
            .map(|(root, source_id)| ScanRoot { source_id, root })
            .collect();
        let real_paths: Vec<PathBuf> = roots
            .iter()
            .map(|root| root.root.real_path().to_path_buf())
            .collect();
        let gate = SafeFs::new(&real_paths, home.deny(None)).expect("valid roots");
        let mut discovery = discover(&gate, &roots).expect("discovered");
        let file = discovery.sources.remove(0).files.remove(0);
        (gate, file)
    }

    /// A home whose default root holds one transcript with `content`.
    fn home_with(content: &[u8]) -> (Home, PathBuf) {
        let home = Home::new();
        let path = home
            .default_root()
            .join("projects")
            .join(PROJECT)
            .join(SESSION);
        write(&path, content);
        (home, path)
    }

    fn open(gate: &SafeFs, file: &DiscoveredFile, start: Start) -> Result<AppendReader, ReadError> {
        AppendReader::open(gate, &file.path, file.observed.key, start)
    }

    /// Every piece the reader hands out until its end, stopping the test once the
    /// resume point passes the length at opening.
    fn drain(reader: &mut AppendReader) -> Vec<Seen> {
        let mut pieces = Vec::new();
        while let Some(piece) = reader.next_piece().expect("read") {
            pieces.push(seen(piece));
            let offset = reader.resume_point().offset;
            assert!(
                offset <= reader.file_state().len,
                "past the length: {offset}"
            );
        }
        pieces
    }

    fn append(path: &Path, bytes: &[u8]) {
        let mut file = OpenOptions::new()
            .append(true)
            .open(path)
            .expect("open to append");
        file.write_all(bytes).expect("append");
    }

    #[test]
    fn appended_transcript_resumes_through_the_gate() {
        let (home, path) = home_with(b"{\"a\":1}\n{\"b\"");
        let (gate, file) = discovered(&home);
        let mut reader = open(&gate, &file, Start::Beginning).expect("opened");
        assert_eq!(drain(&mut reader), [lines(0, FIRST_LINE, b"{\"a\":1}\n")]);
        assert!(reader.at_end());
        let point = reader.resume_point();
        append(&path, b":2}\n");
        let (gate, file) = discovered(&home);
        let mut reader = open(&gate, &file, Start::Resume(point)).expect("resumed");
        assert_eq!(drain(&mut reader), [lines(8, 2, b"{\"b\":2}\n")]);
        assert_eq!(reader.resume_point().offset, 16);
    }

    #[test]
    fn file_state_comes_from_the_opening() {
        let (home, path) = home_with(b"{\"a\":1}\n");
        let (gate, file) = discovered(&home);
        let mut reader = open(&gate, &file, Start::Beginning).expect("opened");
        append(&path, b"{\"b\":2}\n");
        let state = reader.file_state();
        assert_eq!(
            (state.len, state.modified_ns, state.key),
            (
                file.observed.len,
                file.observed.modified_ns,
                file.observed.key
            )
        );
        assert_eq!(drain(&mut reader), [lines(0, FIRST_LINE, b"{\"a\":1}\n")]);
        assert!(reader.at_end());
    }

    #[test]
    fn replaced_file_since_listing_is_changed() {
        let (home, path) = home_with(b"{\"a\":1}\n");
        let (gate, file) = discovered(&home);
        let replacement = path.with_extension("new");
        fs::write(&replacement, b"{\"b\":2}\n").expect("replacement");
        fs::rename(&replacement, &path).expect("replaced");
        let opened = open(&gate, &file, Start::Beginning);
        assert_eq!(opened.err(), Some(ReadError::Changed));
    }

    #[test]
    fn removed_file_is_gone() {
        let (home, path) = home_with(b"{\"a\":1}\n");
        let (gate, file) = discovered(&home);
        fs::remove_file(&path).expect("removed");
        let opened = open(&gate, &file, Start::Beginning);
        assert_eq!(opened.err(), Some(ReadError::Gone));
    }

    #[test]
    fn hard_linked_transcript_is_refused_not_gone() {
        let (home, path) = home_with(b"{\"a\":1}\n");
        let (gate, file) = discovered(&home);
        fs::hard_link(&path, path.with_extension("copy")).expect("hard link");
        let opened = open(&gate, &file, Start::Beginning);
        assert_eq!(
            opened.err(),
            Some(ReadError::Refused(SafeFsError::MultipleLinks))
        );
    }

    #[test]
    fn file_larger_than_the_gate_limit_is_refused_not_gone() {
        let content = b"{\"a\":1}\n";
        let (home, _) = home_with(content);
        let (gate, file) = discovered(&home);
        let gate = gate.with_max_file_bytes(file.observed.len - 1);
        let opened = open(&gate, &file, Start::Beginning);
        assert_eq!(
            opened.err(),
            Some(ReadError::Refused(SafeFsError::TooLarge))
        );
    }
}
