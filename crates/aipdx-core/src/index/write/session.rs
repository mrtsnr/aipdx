//! The session row that the lines of a transcript belong to: its project, time span
//! and title.

use rusqlite::{Connection, OptionalExtension, params};

use super::text::STORED_TEXT_LIMIT;
use crate::safefs::SourceKind;
use crate::sensitive::Sensitive;
use crate::transcript::TitleKind;

/// Opens the row of a main session, or finds it and gives it the file when it has
/// none, as once the row of the file that opened it is deleted; a row marked gone
/// stays its file.
const SESSION_ROW_SQL: &str = "INSERT INTO sessions (session_uuid, agent_id, file_id) \
     VALUES (?1, '', ?2) ON CONFLICT (session_uuid, agent_id) \
     DO UPDATE SET file_id = coalesce(sessions.file_id, excluded.file_id) \
     RETURNING id, project_id";
const FIND_PROJECT_SQL: &str = "SELECT id FROM projects WHERE cwd = ?1";
const ADD_PROJECT_SQL: &str =
    "INSERT INTO projects (cwd, display_name) VALUES (?1, ?2) RETURNING id";
/// Gives a session without a project the project and its working directory, and
/// returns the project that the session has then.
const SESSION_PROJECT_SQL: &str = "UPDATE sessions SET project_id = coalesce(project_id, ?2), \
     cwd = iif(project_id IS NULL, ?3, cwd) WHERE id = ?1 RETURNING project_id";
/// Gives the blocks of a session written without a project the project of the
/// session; it looks them up through the `content_blocks_dup` index.
pub(super) const FILL_BLOCK_PROJECTS_SQL: &str =
    "UPDATE content_blocks SET project_id = ?2 WHERE session_id = ?1 AND project_id IS NULL";

/// Widens the time span of a session to take in the earliest and the latest time
/// given.
const SESSION_TIMES_SQL: &str = "UPDATE sessions SET first_ts = min(coalesce(first_ts, ?2), ?2), \
     last_ts = max(coalesce(last_ts, ?3), ?3) WHERE id = ?1";
/// Titles a session, unless the session has a custom title and the title given is not
/// one: a generated title replaces a title of any other source.
const SESSION_TITLE_SQL: &str = "UPDATE sessions SET title = ?2, title_source = ?3 \
     WHERE id = ?1 AND (?3 = 'custom' OR title_source IS NULL OR title_source <> 'custom')";
/// `title_source` of a title that the user set.
const CUSTOM_TITLE: &str = "custom";
/// `title_source` of a title that the model generated.
const AI_TITLE: &str = "ai";
/// Name ending of a transcript.
const TRANSCRIPT_SUFFIX: &str = ".jsonl";
/// Separator of the parts of a path below a source root, on every platform.
const REL_PATH_SEPARATOR: char = '/';

/// The ids of a session row that the rows of its lines copy.
#[derive(Clone, Copy)]
pub(super) struct SessionRow {
    /// Id of the row.
    pub(super) id: i64,
    /// Project of the session, when it is known.
    pub(super) project_id: Option<i64>,
}

/// What the rows added to a session since its row was last written change in it,
/// kept in a fixed amount of memory.
#[derive(Default)]
pub(super) struct SessionDelta {
    /// Earliest and latest record time.
    times: Option<(i64, i64)>,
    /// Last custom title, as stored.
    custom: Option<Sensitive<String>>,
    /// Last generated title, as stored.
    ai: Option<Sensitive<String>>,
}

impl SessionDelta {
    /// Takes in the time of a row; a row without one changes nothing.
    pub(super) fn add_time(&mut self, ts: Option<i64>) {
        let Some(ts) = ts else {
            return;
        };
        let (first, last) = self.times.get_or_insert((ts, ts));
        *first = (*first).min(ts);
        *last = (*last).max(ts);
    }

    /// Takes in the text of a title record. A custom title wins over a generated one,
    /// the last of a kind over the ones before; a subagent name and empty text change
    /// nothing.
    pub(super) fn add_title(&mut self, kind: TitleKind, text: Option<Sensitive<String>>) {
        let kept = match kind {
            TitleKind::Custom => &mut self.custom,
            TitleKind::Ai => &mut self.ai,
            TitleKind::AgentName => return,
        };
        if let Some(text) = text.filter(|text| !text.expose().is_empty()) {
            *kept = Some(stored_title(text));
        }
    }

    /// Writes what was taken in to the row of the session `session_id`, and starts
    /// again.
    pub(super) fn flush(&mut self, conn: &Connection, session_id: i64) -> rusqlite::Result<()> {
        let delta = std::mem::take(self);
        if let Some((first, last)) = delta.times {
            conn.prepare_cached(SESSION_TIMES_SQL)?
                .execute(params![session_id, first, last])?;
        }
        let title = delta
            .custom
            .map(|text| (text, CUSTOM_TITLE))
            .or_else(|| delta.ai.map(|text| (text, AI_TITLE)));
        if let Some((text, source)) = title {
            conn.prepare_cached(SESSION_TITLE_SQL)?.execute(params![
                session_id,
                text.expose(),
                source
            ])?;
        }
        Ok(())
    }
}

/// The row of the main session `session_uuid`, opened for the file `file_id` when it
/// is missing. A session whose lines come from two files keeps one row, owned by the
/// file that opened it.
pub(super) fn session_row(
    conn: &Connection,
    session_uuid: &str,
    file_id: i64,
) -> rusqlite::Result<SessionRow> {
    conn.prepare_cached(SESSION_ROW_SQL)?
        .query_row(params![session_uuid, file_id], |row| {
            Ok(SessionRow {
                id: row.get(0)?,
                project_id: row.get(1)?,
            })
        })
}

/// Gives the session `session_id` the project of the working directory `cwd`, whose
/// row is added when it is missing, unless the session has a project already. The
/// blocks of the session written without a project then get the project of the
/// session, which is returned.
pub(super) fn set_project(
    conn: &Connection,
    session_id: i64,
    cwd: &Sensitive<String>,
) -> rusqlite::Result<i64> {
    let cwd = cwd.expose().as_str();
    let found = conn
        .prepare_cached(FIND_PROJECT_SQL)?
        .query_row([cwd], |row| row.get(0))
        .optional()?;
    let project_id: i64 = match found {
        Some(id) => id,
        None => conn
            .prepare_cached(ADD_PROJECT_SQL)?
            .query_row(params![cwd, display_name(cwd)], |row| row.get(0))?,
    };
    let project_id: i64 = conn
        .prepare_cached(SESSION_PROJECT_SQL)?
        .query_row(params![session_id, project_id, cwd], |row| row.get(0))?;
    conn.prepare_cached(FILL_BLOCK_PROJECTS_SQL)?
        .execute(params![session_id, project_id])?;
    Ok(project_id)
}

/// The session id that the path of a main transcript below a source root,
/// `projects/<project>/<id>.jsonl`, names, its letter case kept; `None` for any other
/// path, and when the project or the id is empty.
pub(super) fn session_uuid_of(rel_path: &str) -> Option<&str> {
    let mut parts = rel_path.split(REL_PATH_SEPARATOR);
    let (Some(dir), Some(project), Some(name), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return None;
    };
    let id = name.strip_suffix(TRANSCRIPT_SUFFIX)?;
    (dir == SourceKind::Transcript.dir() && !project.is_empty() && !id.is_empty()).then_some(id)
}

/// The name that a project is shown by: the last part of its working directory that
/// is not empty, with `/` and `\` both taken as separators, or the whole directory
/// when no part is, as for `/`.
pub(super) fn display_name(cwd: &str) -> &str {
    cwd.rsplit(['/', '\\'])
        .find(|part| !part.is_empty())
        .unwrap_or(cwd)
}

/// A title as the index stores it: cut to [`STORED_TEXT_LIMIT`] bytes on a character
/// boundary, holding no more memory than it keeps.
pub(super) fn stored_title(text: Sensitive<String>) -> Sensitive<String> {
    let mut text = text.into_inner();
    text.truncate(text.floor_char_boundary(STORED_TEXT_LIMIT));
    text.shrink_to_fit();
    Sensitive::new(text)
}
