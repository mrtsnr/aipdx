-- Index schema, version 1: the tables written by the first indexing pass.
-- Times are Unix milliseconds (UTC) unless the column name says otherwise. Hashes
-- are 64-bit xxh3 values stored as signed integers.

-- Key-value settings of the database; `schema_version` is written by the migration
-- framework after each step.
CREATE TABLE meta (
  key   TEXT PRIMARY KEY,
  value TEXT NOT NULL
) WITHOUT ROWID;

-- Root directories that transcripts are read from.
CREATE TABLE sources (
  id           INTEGER PRIMARY KEY,
  root_path    TEXT NOT NULL UNIQUE,
  origin       TEXT NOT NULL CHECK (origin IN ('default', 'xdg_legacy', 'env', 'user')),
  enabled      INTEGER NOT NULL DEFAULT 1,
  added_at     INTEGER NOT NULL,
  last_scan_at INTEGER
);

-- Incremental indexing state of each transcript file. A rewritten file gets a new
-- row (a new generation); the old row stays with status 'superseded'.
CREATE TABLE files (
  id              INTEGER PRIMARY KEY,
  source_id       INTEGER NOT NULL REFERENCES sources(id) ON DELETE CASCADE,
  rel_path        TEXT NOT NULL,
  kind            TEXT NOT NULL CHECK (kind IN ('main', 'agent', 'workflow', 'backup_copy')),
  generation      INTEGER NOT NULL DEFAULT 0,
  -- Main session that a backup copy belongs to.
  session_id      INTEGER REFERENCES sessions(id) ON DELETE SET NULL,
  -- Size and modification time are written only when indexing reaches the end of
  -- the file, so they stay NULL while the file is partly indexed.
  size            INTEGER,
  mtime_ns        INTEGER,
  file_key        TEXT,
  head_hash       INTEGER,
  indexed_offset  INTEGER NOT NULL DEFAULT 0,
  indexed_lines   INTEGER NOT NULL DEFAULT 0,
  anchor_hash     INTEGER,
  bad_lines       INTEGER NOT NULL DEFAULT 0,
  status          TEXT NOT NULL DEFAULT 'pending'
                  CHECK (status IN ('ok', 'pending', 'partial', 'gone', 'superseded')),
  parser_version  INTEGER NOT NULL DEFAULT 0,
  last_indexed_at INTEGER
);
-- One row per path that is not superseded; a file that comes back after being gone
-- revives its old row instead of opening a new one. Lookups and upserts repeat the
-- condition word for word (the schema module holds it).
CREATE UNIQUE INDEX files_live ON files(source_id, rel_path) WHERE status <> 'superseded';
CREATE INDEX files_not_ok ON files(status) WHERE status <> 'ok';
-- Every generation of a path, and the rows of a source when the source is deleted.
CREATE INDEX files_path ON files(source_id, rel_path);
CREATE INDEX files_session ON files(session_id) WHERE session_id IS NOT NULL;

-- Lines that could not be parsed, without any of their text: only the position,
-- the class of the failure and the format version seen before the line. A version is
-- text of 1 to 64 ASCII letters, digits, '.', '+' and '-'. GLOB and length() stop at a
-- NUL byte and would let any text behind it in, so a NUL byte is refused on its own.
CREATE TABLE parse_errors (
  file_id     INTEGER NOT NULL REFERENCES files(id) ON DELETE CASCADE,
  byte_offset INTEGER NOT NULL,
  category    TEXT NOT NULL CHECK (category IN ('io', 'syntax', 'data', 'eof')),
  line        INTEGER NOT NULL,
  column      INTEGER NOT NULL,
  code        TEXT NOT NULL
              CHECK (code IN ('read_failed', 'invalid_json', 'unexpected_value', 'truncated_line')),
  version     TEXT CHECK (version IS NULL OR (typeof(version) = 'text'
                                              AND length(version) BETWEEN 1 AND 64
                                              AND instr(version, char(0)) = 0
                                              AND version NOT GLOB '*[^0-9A-Za-z.+-]*')),
  PRIMARY KEY (file_id, byte_offset)
) WITHOUT ROWID;

-- Working directories that sessions ran in.
CREATE TABLE projects (
  id           INTEGER PRIMARY KEY,
  cwd          TEXT NOT NULL UNIQUE,
  slug         TEXT,
  display_name TEXT NOT NULL
);

-- Model names as they appear in transcripts.
CREATE TABLE models (
  id       INTEGER PRIMARY KEY,
  raw_name TEXT NOT NULL UNIQUE
);

-- Main sessions (empty agent_id) and subagent sessions in one table.
CREATE TABLE sessions (
  id                  INTEGER PRIMARY KEY,
  session_uuid        TEXT NOT NULL,
  agent_id            TEXT NOT NULL DEFAULT '',
  parent_id           INTEGER REFERENCES sessions(id) ON DELETE SET NULL,
  file_id             INTEGER REFERENCES files(id) ON DELETE SET NULL,
  project_id          INTEGER REFERENCES projects(id),
  cwd                 TEXT,
  git_branch          TEXT,
  config_root         TEXT,
  first_ts            INTEGER,
  last_ts             INTEGER,
  title               TEXT,
  title_source        TEXT CHECK (title_source IN ('custom', 'ai', 'agent_name', 'first_prompt', 'none')),
  cli_version         TEXT,
  msg_count           INTEGER NOT NULL DEFAULT 0,
  user_msg_count      INTEGER NOT NULL DEFAULT 0,
  assistant_msg_count INTEGER NOT NULL DEFAULT 0,
  tool_use_count      INTEGER NOT NULL DEFAULT 0,
  subagent_count      INTEGER NOT NULL DEFAULT 0,
  in_tok              INTEGER NOT NULL DEFAULT 0,
  out_tok             INTEGER NOT NULL DEFAULT 0,
  cw5m_tok            INTEGER NOT NULL DEFAULT 0,
  cw1h_tok            INTEGER NOT NULL DEFAULT 0,
  cr_tok              INTEGER NOT NULL DEFAULT 0,
  cost_usd            REAL,
  cost_status         TEXT CHECK (cost_status IN ('ok', 'partial', 'unpriced', 'none')),
  models_json         TEXT,
  source_gone         INTEGER NOT NULL DEFAULT 0,
  has_incomplete      INTEGER NOT NULL DEFAULT 0,
  -- Session that this one was resumed or forked from.
  copy_of             INTEGER REFERENCES sessions(id) ON DELETE SET NULL,
  UNIQUE (session_uuid, agent_id)
);
CREATE INDEX sessions_recent         ON sessions(last_ts DESC, id DESC) WHERE agent_id = '';
CREATE INDEX sessions_project_recent ON sessions(project_id, last_ts DESC, id DESC) WHERE agent_id = '';
CREATE INDEX sessions_parent         ON sessions(parent_id) WHERE parent_id IS NOT NULL;
-- Foreign key columns: deleting a file, a project or a session looks its rows up.
CREATE INDEX sessions_file           ON sessions(file_id) WHERE file_id IS NOT NULL;
CREATE INDEX sessions_project        ON sessions(project_id) WHERE project_id IS NOT NULL;
CREATE INDEX sessions_copy_of        ON sessions(copy_of) WHERE copy_of IS NOT NULL;

-- One row per transcript line; (file_id, byte_offset) leads back to the source.
CREATE TABLE messages (
  id                 INTEGER PRIMARY KEY,
  session_id         INTEGER NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
  file_id            INTEGER NOT NULL REFERENCES files(id) ON DELETE CASCADE,
  line_no            INTEGER NOT NULL,
  byte_offset        INTEGER NOT NULL,
  byte_len           INTEGER NOT NULL,
  line_hash          INTEGER,
  uuid               TEXT,
  parent_uuid        TEXT,
  type               TEXT NOT NULL,
  subtype            TEXT,
  role               TEXT,
  origin_kind        TEXT,
  is_sidechain       INTEGER NOT NULL DEFAULT 0,
  is_meta            INTEGER NOT NULL DEFAULT 0,
  is_compact_summary INTEGER NOT NULL DEFAULT 0,
  is_copy            INTEGER NOT NULL DEFAULT 0,
  -- Line of an older generation that the rewritten file no longer has.
  carried            INTEGER NOT NULL DEFAULT 0,
  ts                 INTEGER,
  model_id           INTEGER REFERENCES models(id),
  effort             TEXT,
  api_message_id     TEXT,
  request_id         TEXT,
  usage_key          TEXT,
  in_tok             INTEGER,
  out_tok            INTEGER,
  cw_tok             INTEGER,
  cw5m_tok           INTEGER,
  cw1h_tok           INTEGER,
  cr_tok             INTEGER,
  speed              TEXT,
  service_tier       TEXT,
  geo                TEXT,
  logged_cost_usd    REAL,
  stop_reason        TEXT,
  refusal_category   TEXT,
  iterations_json    TEXT,
  is_final           INTEGER NOT NULL DEFAULT 0,
  UNIQUE (file_id, byte_offset)
);
CREATE INDEX messages_session_order ON messages(session_id, ts, id);
CREATE INDEX messages_usage_key     ON messages(usage_key) WHERE usage_key IS NOT NULL;
CREATE INDEX messages_uuid          ON messages(uuid) WHERE uuid IS NOT NULL;
CREATE INDEX messages_api_msg       ON messages(api_message_id) WHERE api_message_id IS NOT NULL;

-- Stored text of each content block, flattened and within the storage limits. The
-- filter columns of the search path are copied here so that search needs no join.
CREATE TABLE content_blocks (
  id          INTEGER PRIMARY KEY,
  message_id  INTEGER NOT NULL REFERENCES messages(id) ON DELETE CASCADE,
  block_index INTEGER NOT NULL,
  kind        TEXT NOT NULL CHECK (kind IN ('text', 'tool_use', 'tool_result', 'thinking',
                'redacted_thinking', 'image', 'document', 'title', 'other')),
  session_id  INTEGER NOT NULL,
  project_id  INTEGER,
  ts          INTEGER,
  role        TEXT,
  is_subagent INTEGER NOT NULL DEFAULT 0,
  tool_name   TEXT,
  tool_use_id TEXT,
  is_error    INTEGER,
  is_copy     INTEGER NOT NULL DEFAULT 0,
  text        TEXT,
  text_len    INTEGER NOT NULL DEFAULT 0,
  truncated   INTEGER NOT NULL DEFAULT 0,
  text_hash   INTEGER,
  fts_state   INTEGER NOT NULL DEFAULT 0 CHECK (fts_state IN (0, 1, 2)),
  doc_id      INTEGER,
  UNIQUE (message_id, block_index)
);
-- No two blocks hold the same search document id at once. The index does not keep an
-- id from coming back after its block is deleted; that is left to the writer's id counter.
CREATE UNIQUE INDEX content_blocks_doc     ON content_blocks(doc_id) WHERE doc_id IS NOT NULL;
CREATE INDEX        content_blocks_pending ON content_blocks(ts, id) WHERE fts_state = 0;
CREATE INDEX        content_blocks_tool    ON content_blocks(tool_name, ts) WHERE tool_name IS NOT NULL;
CREATE INDEX        content_blocks_dup     ON content_blocks(session_id, text_hash);
