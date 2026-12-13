//! Writes the rows of the lines of one transcript, in file order, inside a transaction
//! of the caller, which also begins and ends it.
//!
//! A line whose place in its file holds a message row already adds nothing, its
//! blocks included, so lines written twice leave the tables as they were.
//!
//! After a database error the transaction may be gone. On an I/O error SQLite has
//! rolled the whole transaction back itself and left the connection in autocommit mode;
//! on a full disk or when memory runs out it has done that or taken back only the
//! failed statement, so the transaction may be ended or still open, which the caller
//! cannot know beforehand; on others, such as a failed constraint, the rows written
//! before stay in it. Nothing more is written through it then, since each further
//! statement could be committed on its own. The caller drops the transaction, which
//! rolls back whatever is still open, rather than ending it with a rollback, which
//! fails when no transaction is left; it drops the writer too and forgets the model ids
//! of the pass ([`ModelIds::forget`]). An id kept past the rollback may name no row,
//! and the next write fails, or a row that another model name got since, and the next
//! line of the kept name is stored with that model without an error.

use std::collections::HashMap;
use std::ops::AddAssign;

use rusqlite::{Connection, OptionalExtension, Transaction, params};

use super::error::WriteError;
use super::rows::{IssueRow, LineRow, MessageRow, RecordFields};
use super::session::{SessionDelta, SessionRow, session_row, set_project};

/// Inserts a message row unless its place holds one, and returns its id when it does
/// not.
const MESSAGE_SQL: &str = "INSERT INTO messages (session_id, file_id, line_no, byte_offset, \
     byte_len, line_hash, uuid, parent_uuid, type, role, origin_kind, is_sidechain, is_meta, \
     is_compact_summary, ts, model_id, effort, api_message_id, request_id, in_tok, out_tok, \
     cw_tok, cr_tok, stop_reason, is_final) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, \
     ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21, ?22, ?23, ?24, ?25) \
     ON CONFLICT (file_id, byte_offset) DO NOTHING RETURNING id";
const BLOCK_SQL: &str = "INSERT INTO content_blocks (message_id, block_index, kind, \
     session_id, project_id, ts, role, tool_name, tool_use_id, is_error, text, text_len, \
     truncated, text_hash) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14) \
     ON CONFLICT (message_id, block_index) DO NOTHING";
const COUNT_ISSUES_SQL: &str = "SELECT count(*) FROM parse_errors WHERE file_id = ?1";
const ISSUE_SQL: &str = "INSERT INTO parse_errors (file_id, byte_offset, category, line, \
     column, code, version) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7) \
     ON CONFLICT (file_id, byte_offset) DO NOTHING";
/// Most parse error rows of one file; later lines that cannot be parsed are only
/// counted.
const MAX_ISSUES_PER_FILE: i64 = 100;
const FIND_MODEL_SQL: &str = "SELECT id FROM models WHERE raw_name = ?1";
const ADD_MODEL_SQL: &str = "INSERT INTO models (raw_name) VALUES (?1) RETURNING id";
/// Most model names kept; the next one empties the cache. With the length of a kept
/// name limited too, names read from transcripts cannot grow it without end.
const MAX_CACHED_MODELS: usize = 1024;
/// Longest model name kept, in bytes; a longer one is looked up each time.
const MAX_CACHED_MODEL_NAME_BYTES: usize = 256;

/// Why writing a line stopped.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Halt {
    /// The database refused a statement.
    Database(WriteError),
    /// A line number, offset, length or column does not fit an index integer; the
    /// line wrote nothing.
    OutOfRange,
}

impl From<rusqlite::Error> for Halt {
    fn from(error: rusqlite::Error) -> Self {
        Self::Database(error.into())
    }
}

/// A position as an index integer, which is signed.
pub(super) fn int(value: u64) -> Result<i64, Halt> {
    i64::try_from(value).map_err(|_| Halt::OutOfRange)
}

/// The ids of the model names that a pass has looked up. They hold only while the
/// transactions that added them stand: see [`ModelIds::forget`].
#[derive(Default)]
pub(crate) struct ModelIds {
    ids: HashMap<String, i64>,
}

impl ModelIds {
    /// The id of the model `name`, whose row is added when it is missing. A name longer
    /// than [`MAX_CACHED_MODEL_NAME_BYTES`] is not kept.
    pub(super) fn id(&mut self, conn: &Connection, name: &str) -> rusqlite::Result<i64> {
        if let Some(&id) = self.ids.get(name) {
            return Ok(id);
        }
        let found = conn
            .prepare_cached(FIND_MODEL_SQL)?
            .query_row([name], |row| row.get(0))
            .optional()?;
        let id = match found {
            Some(id) => id,
            None => conn
                .prepare_cached(ADD_MODEL_SQL)?
                .query_row([name], |row| row.get(0))?,
        };
        if name.len() > MAX_CACHED_MODEL_NAME_BYTES {
            return Ok(id);
        }
        if self.ids.len() >= MAX_CACHED_MODELS {
            self.ids.clear();
        }
        self.ids.insert(name.to_owned(), id);
        Ok(id)
    }

    /// Forgets every id. Called whenever a transaction rolls back: a kept id of a row
    /// that the rollback removed can later name the row of another model.
    pub(crate) fn forget(&mut self) {
        self.ids.clear();
    }
}

/// What a writer has added, and the lines it was given that could not be parsed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct LineCounts {
    /// Message rows added.
    pub(crate) messages: u64,
    /// Content block rows added.
    pub(crate) blocks: u64,
    /// Lines that could not be parsed or read, written or not.
    pub(crate) bad_lines: u64,
    /// Parse error rows added.
    pub(crate) issues_kept: u64,
}

impl AddAssign for LineCounts {
    fn add_assign(&mut self, other: Self) {
        self.messages += other.messages;
        self.blocks += other.blocks;
        self.bad_lines += other.bad_lines;
        self.issues_kept += other.issues_kept;
    }
}

/// Writes the rows of the lines of one transcript file. The session row is opened with
/// the first message row. A writer whose transaction rolled back is not used again:
/// its session or project may name a row that is gone, or one that another writer
/// added since, which would then silently get the lines or blocks; nothing in the
/// types prevents it.
///
/// A session has one writer at a time: the caller writes its files one after the
/// other. A writer that holds its session without a project keeps writing blocks
/// without one after another writer gives the session a project. They are filled in
/// when a new line of such a writer names a working directory: every block of the
/// session without a project then gets the project the session has.
pub(super) struct LineWriter<'f> {
    file_id: i64,
    session_uuid: &'f str,
    session: Option<SessionRow>,
    stored_issues: i64,
    counts: LineCounts,
    delta: SessionDelta,
}

impl<'f> LineWriter<'f> {
    /// A writer for the file row `file_id`, whose lines belong to the main session
    /// `session_uuid`; it reads how many parse error rows the file holds.
    pub(super) fn new(
        tx: &Transaction<'_>,
        file_id: i64,
        session_uuid: &'f str,
    ) -> Result<Self, WriteError> {
        let stored_issues = tx
            .prepare_cached(COUNT_ISSUES_SQL)?
            .query_row([file_id], |row| row.get(0))?;
        Ok(Self {
            file_id,
            session_uuid,
            session: None,
            stored_issues,
            counts: LineCounts::default(),
            delta: SessionDelta::default(),
        })
    }

    /// Writes the rows of one line.
    ///
    /// # Errors
    /// [`Halt::OutOfRange`] before anything of the line is written, and the transaction
    /// stays open; or [`Halt::Database`], after which SQLite may have ended the
    /// transaction or left it open, and nothing more is written through it either way
    /// (see the module docs).
    pub(super) fn write(
        &mut self,
        tx: &Transaction<'_>,
        row: LineRow,
        models: &mut ModelIds,
    ) -> Result<(), Halt> {
        match row {
            LineRow::Message(message) => self.write_message(tx, *message, models),
            LineRow::Issue(issue) => self.write_issue(tx, &issue),
        }
    }

    /// Writes to the session row the earliest and latest time and the title of the rows
    /// added since the last call. Called before each commit of the transaction: what a
    /// batch committed without it took in waits for the writer's next call, and is
    /// lost if the writer is dropped first.
    ///
    /// # Errors
    /// The database refused a statement, after which SQLite may have ended the
    /// transaction or left it open, and nothing more is written through it either way
    /// (see the module docs).
    pub(super) fn end_batch(&mut self, tx: &Transaction<'_>) -> Result<(), WriteError> {
        if let Some(session) = self.session {
            self.delta.flush(tx, session.id)?;
        }
        Ok(())
    }

    /// What the writer has added so far.
    pub(super) const fn counts(&self) -> LineCounts {
        self.counts
    }

    /// Writes a message row and, when it is new, the rows of its blocks, which copy its
    /// session, project, time and role. A new row with a working directory first gives
    /// a session without a project the project of that directory; later directories
    /// change nothing.
    fn write_message(
        &mut self,
        conn: &Connection,
        row: MessageRow,
        models: &mut ModelIds,
    ) -> Result<(), Halt> {
        let position = row.position;
        let (line_no, offset) = (int(position.line_no)?, int(position.byte_offset)?);
        let byte_len = int(position.byte_len)?;
        let mut session = self.session(conn)?;
        let (user, assistant) = match &row.record {
            RecordFields::User(fields) => (Some(fields), None),
            RecordFields::Assistant(fields) => (None, Some(fields)),
            RecordFields::Title(..) => (None, None),
        };
        let model = assistant.and_then(|fields| fields.model.as_deref());
        let model_id = model.map(|name| models.id(conn, name)).transpose()?;
        let role = row.record.role();
        let id: Option<i64> = conn
            .prepare_cached(MESSAGE_SQL)?
            .query_row(
                params![
                    session.id,
                    self.file_id,
                    line_no,
                    offset,
                    byte_len,
                    position.line_hash,
                    row.uuid,
                    row.parent_uuid,
                    row.record.type_name(),
                    role,
                    user.and_then(|fields| fields.origin_kind.as_deref()),
                    row.is_sidechain,
                    user.is_some_and(|fields| fields.is_meta),
                    user.is_some_and(|fields| fields.is_compact_summary),
                    row.ts,
                    model_id,
                    assistant.and_then(|fields| fields.effort.as_deref()),
                    assistant.and_then(|fields| fields.api_message_id.as_deref()),
                    assistant.and_then(|fields| fields.request_id.as_deref()),
                    assistant.and_then(|fields| fields.in_tok),
                    assistant.and_then(|fields| fields.out_tok),
                    assistant.and_then(|fields| fields.cw_tok),
                    assistant.and_then(|fields| fields.cr_tok),
                    assistant.and_then(|fields| fields.stop_reason.as_deref()),
                    assistant.is_some_and(|fields| fields.is_final),
                ],
                |found| found.get(0),
            )
            .optional()?;
        let Some(message_id) = id else {
            return Ok(());
        };
        self.counts.messages += 1;
        if let (None, Some(cwd)) = (session.project_id, &row.cwd) {
            session.project_id = Some(set_project(conn, session.id, cwd)?);
            self.session = Some(session);
        }
        self.delta.add_time(row.ts);
        if let RecordFields::Title(kind, text) = row.record {
            self.delta.add_title(kind, text);
        }
        let mut insert = conn.prepare_cached(BLOCK_SQL)?;
        for block in row.blocks {
            let text = block.text.as_ref().map(|text| text.expose().as_str());
            let added = insert.execute(params![
                message_id,
                block.block_index,
                block.kind.name(),
                session.id,
                session.project_id,
                row.ts,
                role,
                block.tool_name,
                block.tool_use_id,
                block.is_error,
                text,
                block.text_len,
                block.truncated,
                block.text_hash,
            ])?;
            self.counts.blocks += u64::from(added == 1);
        }
        Ok(())
    }

    /// Writes a parse error row unless the file holds the most kept already.
    fn write_issue(&mut self, conn: &Connection, row: &IssueRow) -> Result<(), Halt> {
        let issue = row.issue;
        let (offset, line) = (int(row.byte_offset)?, int(issue.line)?);
        let column = int(issue.column)?;
        self.counts.bad_lines += 1;
        if self.stored_issues >= MAX_ISSUES_PER_FILE {
            return Ok(());
        }
        let added = conn.prepare_cached(ISSUE_SQL)?.execute(params![
            self.file_id,
            offset,
            issue.category.as_str(),
            line,
            column,
            issue.code.as_str(),
            row.version,
        ])? == 1;
        self.stored_issues += i64::from(added);
        self.counts.issues_kept += u64::from(added);
        Ok(())
    }

    /// The session row, opened with the first message row of the writer.
    fn session(&mut self, conn: &Connection) -> rusqlite::Result<SessionRow> {
        if let Some(session) = self.session {
            return Ok(session);
        }
        let session = session_row(conn, self.session_uuid, self.file_id)?;
        self.session = Some(session);
        Ok(session)
    }
}
