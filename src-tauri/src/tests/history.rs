//! The project, session list and session commands as the window calls them, on the
//! mock runtime with the capabilities and the command manifest of the application,
//! over an index that a launch fills from transcripts in a temporary home.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::thread;

use aipdx_core::dto::error::{AppError, ErrorKind};
use aipdx_core::index::query::{MESSAGE_PAGE_MAX, SESSION_PAGE_MAX};
use aipdx_core::index::service::StartFailure;
use serde_json::{Map, Value, json};
use tauri::ipc::InvokeBody;
use tauri::{Listener, Manager};
use tempfile::TempDir;

use super::environment::{output_of, wait};
use super::{
    INDEXING_LIMIT, IPC_MODULE, OTHER_WINDOW_LABEL, PAGE_TYPE, PROMPT_LIMIT, STATUS_COMMAND,
    TestApp, assert_generic_shape, assert_shape, invoke_with, open_window,
};
use crate::commands::history::{read_index, run_query};
use crate::indexer::{self, BuildKind, LaunchInputs, PROGRESS_EVENT};
use crate::panics;
use crate::state::AppState;

/// The generated types of the answers.
const PROJECT_TYPE: &str = include_str!("../../../src/lib/gen/ProjectSummary.ts");
const VIEW_TYPE: &str = include_str!("../../../src/lib/gen/SessionView.ts");
/// The sources that declare, allow and register the commands.
const BUILD_SCRIPT: &str = include_str!("../../build.rs");
const CAPABILITY: &str = include_str!("../../capabilities/default.json");
const LIB_SOURCE: &str = include_str!("../lib.rs");
const HISTORY_SOURCE: &str = include_str!("../commands/history.rs");
const STATUS_SOURCE: &str = include_str!("../commands/status.rs");
/// The files of `src/commands` today: `mod.rs`, `history.rs`, `smoke.rs`, `status.rs`.
const COMMAND_SOURCE_FILES: usize = 4;
/// What runs a future to its end on the calling thread.
const BLOCK_ON: &str = "block_on";

const LIST_PROJECTS: &str = "list_projects";
const LIST_SESSIONS: &str = "list_sessions";
const GET_SESSION: &str = "get_session";
const COMMANDS: [&str; 3] = [LIST_PROJECTS, LIST_SESSIONS, GET_SESSION];
/// The name the commands take their request under.
const REQUEST_ARGUMENT: &str = "request";

/// Text that the transcripts hold in their messages, working directories and folder
/// names, and that no error, log or event may hold.
const CANARY: &str = "canary-5e1d7a";
/// The project folders of the filled home, with their working directories and the
/// number of sessions in each.
const ALPHA: (&str, &str, usize) = ("-w-alpha-canary-5e1d7a", "/w/alpha-canary-5e1d7a", 3);
const BETA: (&str, &str, usize) = ("-w-beta", "/w/beta", 1);
/// The messages of every session that the filled home holds.
const MESSAGES: usize = 3;
/// A well-formed session id that no transcript has.
const ABSENT_SESSION: usize = 0xff;
/// A root id that no root has.
const ABSENT_ROOT: i64 = 999_999;
/// A page size that takes every session and message of the filled home.
const WHOLE_PAGE: u32 = 50;
/// The length of the long working directory, and the most of it that the header of a
/// session shows.
const LONG_CWD: usize = 64 * 1024;
const HEADER_TEXT_MAX: usize = 4 * 1024;
/// The longest subagent id that a session request may name.
const AGENT_ID_MAX_LEN: usize = 64;

/// What the IPC module of the frontend names the kinds of a bare runtime error.
const UNKNOWN_KIND: &str = "unknown";
const NOT_ALLOWED_KIND: &str = "ipc.not_allowed";
/// Where the IPC module states how it reads a bare runtime error.
const RUNTIME_RULE: &str = "function runtimeErrorKind(";

/// Set in the copy of the test binary that panics a query with the panic hook of the
/// application.
const COPY_VAR: &str = "AIPDX_TEST_HISTORY_OUTPUT";
/// The full name of the test, as the test binary filters it.
const COPY_TEST: &str =
    "tests::history::the_output_of_the_process_holds_no_transcript_text_and_no_panic_message";

/// A temporary home with transcripts in its default root, and a data directory beside
/// it.
struct Home {
    temp: TempDir,
    home: PathBuf,
    data: PathBuf,
}

impl Home {
    /// A home without any transcript folder.
    fn empty() -> Self {
        let temp = tempfile::tempdir().expect("a temporary directory");
        let home = temp.path().join("home");
        std::fs::create_dir_all(&home).expect("a home directory");
        let data = temp.path().join("data");
        Self { temp, home, data }
    }

    /// A home with the projects [`ALPHA`] and [`BETA`]; the sessions are numbered from
    /// one, the latest last.
    fn filled() -> Self {
        let home = Self::empty();
        let mut number = 0;
        for (folder, cwd, sessions) in [ALPHA, BETA] {
            for _ in 0..sessions {
                number += 1;
                home.write_session(folder, cwd, number);
            }
        }
        home
    }

    /// Writes session `number` of [`MESSAGES`] messages in the project `folder`.
    fn write_session(&self, folder: &str, cwd: &str, number: usize) {
        let project = self.home.join(".claude").join("projects").join(folder);
        std::fs::create_dir_all(&project).expect("a project directory");
        let id = session_id(number);
        let time = |minute: usize| format!("2026-01-{number:02}T00:{minute:02}:00Z");
        let message = |minute: usize, kind: &str, content: Value| {
            json!({
                "type": kind,
                "uuid": format!("10000000-0000-4000-8000-{:012x}", number * 10 + minute),
                "sessionId": id,
                "cwd": cwd,
                "timestamp": time(minute),
                "message": {"role": kind, "content": content},
            })
        };
        let lines = [
            message(1, "user", json!(format!("question {CANARY}"))),
            message(
                2,
                "assistant",
                json!([
                    {"type": "text", "text": format!("answer {CANARY}")},
                    {"type": "tool_use", "id": "toolu_01", "name": "Read",
                     "input": {"file_path": format!("{cwd}/notes")}},
                ]),
            ),
            message(
                3,
                "user",
                json!([{"type": "tool_result", "tool_use_id": "toolu_01",
                        "content": format!("result {CANARY}"), "is_error": false}]),
            ),
        ];
        let text: String = lines.iter().map(|line| format!("{line}\n")).collect();
        std::fs::write(project.join(format!("{id}.jsonl")), text).expect("a transcript");
    }

    /// The inputs of a development launch asked to index this home.
    fn inputs(&self) -> LaunchInputs {
        LaunchInputs {
            data_dir: Some(self.data.clone()),
            home: Some(self.home.clone()),
            claude_config_dir: None,
            anthropic_config_dir: None,
            dev_index: Some(OsString::from("1")),
        }
    }

    /// Starts the indexing of this home in `app`, without waiting for it.
    fn start(&self, app: &TestApp) {
        let startup = indexer::startup(self.inputs(), BuildKind::Development);
        indexer::start(app.handle(), startup);
    }

    /// Indexes this home in `app` and waits for the end of the indexing.
    fn index(&self, app: &TestApp) {
        self.start(app);
        let events = app.events_to_the_end();
        let last = events.last().expect("an event");
        assert_eq!(last["phase"], "ready", "{events:?}");
    }
}

/// An application whose index holds the filled home.
fn filled_app() -> (TestApp, Home) {
    let app = TestApp::new();
    let home = Home::filled();
    home.index(&app);
    (app, home)
}

/// The id of session `number`.
fn session_id(number: usize) -> String {
    format!("00000000-0000-4000-8000-{number:012x}")
}

/// Calls `command` from the main window with `request` under its argument name.
fn call(app: &TestApp, command: &str, request: Value) -> Result<Value, Value> {
    invoke_with(
        &app.window,
        command,
        InvokeBody::Json(json!({ REQUEST_ARGUMENT: request })),
    )
}

/// The request of the project list, for `root`.
fn projects_request(root: Option<i64>) -> Value {
    json!({"root_id": root})
}

/// The request of a page of `limit` sessions of `project`, after `cursor`.
fn sessions_request(project: Option<i64>, cursor: Option<&Value>, limit: u32) -> Value {
    json!({"project_id": project, "root_id": null, "cursor": cursor, "limit": limit})
}

/// The request of a page of `limit` messages of the main conversation of session `id`,
/// after `cursor`.
fn session_request(id: &str, cursor: Option<&Value>, limit: u32) -> Value {
    json!({"id": id, "agent_id": null, "cursor": cursor, "limit": limit})
}

/// A request of each command that finds nothing to fail on in a filled index.
fn valid_requests() -> [(&'static str, Value); 3] {
    [
        (LIST_PROJECTS, projects_request(None)),
        (LIST_SESSIONS, sessions_request(None, None, WHOLE_PAGE)),
        (
            GET_SESSION,
            session_request(&session_id(1), None, WHOLE_PAGE),
        ),
    ]
}

/// The project list, each row checked against the generated type.
fn projects(app: &TestApp, root: Option<i64>) -> Vec<Map<String, Value>> {
    let answer = call(app, LIST_PROJECTS, projects_request(root)).expect("the projects");
    let Value::Array(rows) = answer else {
        panic!("the project list is an array: {answer}");
    };
    rows.into_iter()
        .map(|row| {
            let Value::Object(row) = row else {
                panic!("a project is an object: {row}");
            };
            assert_shape(&row, PROJECT_TYPE);
            row
        })
        .collect()
}

/// A page of the session list, checked against the generated type.
fn sessions(app: &TestApp, request: Value) -> Map<String, Value> {
    let answer = call(app, LIST_SESSIONS, request).expect("a page of sessions");
    let Value::Object(page) = answer else {
        panic!("a page is an object: {answer}");
    };
    assert_generic_shape(&page, PAGE_TYPE, Some("SessionSummary"));
    page
}

/// A page of a session, checked against the generated type.
fn session(app: &TestApp, request: Value) -> Map<String, Value> {
    let answer = call(app, GET_SESSION, request).expect("a page of a session");
    let Value::Object(view) = answer else {
        panic!("a session is an object: {answer}");
    };
    assert_shape(&view, VIEW_TYPE);
    view
}

/// The ids of the items of `page`.
fn ids_of(page: &Value) -> Vec<Value> {
    page["items"]
        .as_array()
        .expect("items")
        .iter()
        .map(|item| item["id"].clone())
        .collect()
}

/// Calls `command` from the main window with `body` on a thread of its own, and fails
/// when no answer comes within [`PROMPT_LIMIT`], so that a call that waits fails the
/// test instead of holding it.
fn within_the_prompt_limit(app: &TestApp, command: &str, body: InvokeBody) -> Result<Value, Value> {
    let (window, name) = (app.window.clone(), command.to_owned());
    let (sent, answer) = mpsc::channel();
    thread::spawn(move || {
        let _ = sent.send(invoke_with(&window, &name, body));
    });
    answer
        .recv_timeout(PROMPT_LIMIT)
        .unwrap_or_else(|_| panic!("{command} waited"))
}

/// Walks the pages of one item that `page_after` gives for a cursor, from the first
/// page, over a list of `items`, and returns the ids of the items in the order of the
/// pages. Fails as soon as a page gives back the cursor it was asked with, or the walk
/// takes more pages than the list has items and one, so that a cursor that does not
/// move on fails the test instead of holding it.
fn walk_pages(items: usize, mut page_after: impl FnMut(Option<&Value>) -> Value) -> Vec<Value> {
    let mut seen = Vec::new();
    let mut cursor: Option<Value> = None;
    for _ in 0..=items {
        let page = page_after(cursor.as_ref());
        seen.extend(ids_of(&page));
        let next = &page["next_cursor"];
        if next.is_null() {
            return seen;
        }
        assert_ne!(Some(next), cursor.as_ref(), "the cursor does not move on");
        cursor = Some(next.clone());
    }
    panic!("the walk over {items} items takes more pages than that and one");
}

/// Checks that `answer` is the error of `kind` with its fixed message, and nothing
/// more.
fn assert_error(answer: Result<Value, Value>, kind: ErrorKind) {
    let error = answer.expect_err("the call fails");
    let expected = serde_json::to_value(AppError::new(kind)).expect("the error serializes");
    assert_eq!(error, expected);
}

/// Checks that `answer` is a bare runtime error that the frontend reads as `kind`, and
/// that it holds no transcript text and no path of `home`.
fn assert_runtime_error(answer: Result<Value, Value>, command: &str, kind: &str, home: &Path) {
    let error = answer.expect_err("the call fails");
    let Value::String(message) = error else {
        panic!("the runtime rejects with a bare message: {error}");
    };
    assert_eq!(frontend_kind(command, &message), kind, "{message}");
    assert!(!message.contains(CANARY), "{message}");
    assert!(!message.contains(&*home.to_string_lossy()), "{message}");
}

/// The kind that the IPC module of the frontend gives a bare runtime error `message` of
/// a call of `command`, by the rule written in that module: a message equal to one of
/// its forms gets the kind that the form returns, one that starts with one of its
/// prefixes gets the refused kind, and any other one the last kind.
fn frontend_kind(command: &str, message: &str) -> String {
    let start = IPC_MODULE
        .find(RUNTIME_RULE)
        .expect("the rule is in the module");
    let rule = &IPC_MODULE[start..];
    let rule = &rule[..rule.find("\n}\n").expect("the rule ends")];
    let fill = |form: &str| form.replace("${command}", command);
    let mut exact = Vec::new();
    let mut prefixes = Vec::new();
    let mut refused = None;
    for line in rule.lines().map(str::trim) {
        if let Some(rest) = line.strip_prefix("if (message === `") {
            let (form, kind) = rest.split_once("`) return ").expect("a form and its kind");
            exact.push((fill(form), constant(kind)));
        } else if let Some(rest) = line.split_once("message.startsWith(`").map(|(_, r)| r) {
            prefixes.push(fill(&rest[..rest.find('`').expect("the prefix ends")]));
        } else if let Some(rest) = line.strip_prefix("return refused ? ") {
            let (yes, no) = rest.split_once(" : ").expect("two kinds");
            refused = Some((constant(yes), constant(no)));
        }
    }
    assert_eq!(
        (exact.len(), prefixes.len()),
        (2, 3),
        "the rule reads as expected"
    );
    let (yes, no) = refused.expect("the rule ends with the refused kind");
    if let Some((_, kind)) = exact.iter().find(|(form, _)| form == message) {
        return kind.clone();
    }
    if prefixes
        .iter()
        .any(|prefix| message.starts_with(prefix.as_str()))
    {
        yes
    } else {
        no
    }
}

/// The value of the string constant `name` of the IPC module.
fn constant(name: &str) -> String {
    let declaration = format!("export const {} = '", name.trim());
    let start = IPC_MODULE
        .find(&declaration)
        .expect("the constant is declared")
        + declaration.len();
    let rest = &IPC_MODULE[start..];
    rest[..rest.find('\'').expect("the value ends")].to_owned()
}

#[test]
fn every_command_is_declared_allowed_and_registered_for_every_build() {
    let capability: Value = serde_json::from_str(CAPABILITY).expect("the capability is JSON");
    let permissions = capability["permissions"].as_array().expect("permissions");
    for command in COMMANDS {
        assert!(
            BUILD_SCRIPT.contains(&format!("\"{command}\"")),
            "{command}"
        );
        let permission = format!("allow-{}", command.replace('_', "-"));
        assert!(permissions.contains(&json!(permission)), "{permission}");
        let handler = format!("commands::history::{command},");
        assert_eq!(LIB_SOURCE.matches(&handler).count(), 1, "{handler}");
    }
}

#[test]
fn every_command_is_async_and_no_command_blocks_on_a_future() {
    // A command that is not async runs on the main thread, where a call that waits for a
    // reader freezes the window; the mock runtime runs both kinds alike.
    for (source, command) in [
        (HISTORY_SOURCE, LIST_PROJECTS),
        (HISTORY_SOURCE, LIST_SESSIONS),
        (HISTORY_SOURCE, GET_SESSION),
        (STATUS_SOURCE, STATUS_COMMAND),
    ] {
        let declaration = format!("pub async fn {command}(");
        assert_eq!(source.matches(&declaration).count(), 1, "{declaration}");
    }
    let commands = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("src")
        .join("commands");
    let mut files = 0;
    for entry in std::fs::read_dir(&commands).expect("the command sources") {
        let path = entry.expect("an entry").path();
        let source = std::fs::read_to_string(&path).expect("a source file");
        assert!(!source.contains(BLOCK_ON), "{}", path.display());
        files += 1;
    }
    assert!(files >= COMMAND_SOURCE_FILES, "{files}");
}

#[test]
fn a_query_that_panics_on_the_command_path_is_internal_and_gives_its_reader_back() {
    let (app, _home) = filled_app();
    let state = app.handle().state::<AppState>();
    let answer =
        tauri::async_runtime::block_on(read_index::<()>(state.inner(), |_| panic!("{CANARY}")));
    assert_eq!(answer, Err(AppError::new(ErrorKind::Internal)));
    let text = serde_json::to_string(&answer).expect("the answer serializes");
    assert!(!text.contains(CANARY), "{text}");
    // Taken on a thread of its own: a reader that was not given back would make the
    // second one wait for ever.
    let readers = state.index().readers().expect("the readers");
    let (sent, taken) = mpsc::channel();
    thread::spawn(move || {
        let both = [readers.get(), readers.get()];
        let _ = sent.send(both.iter().all(Result::is_ok));
    });
    let both_taken = taken
        .recv_timeout(PROMPT_LIMIT)
        .unwrap_or_else(|_| panic!("a reader was not given back to the pool after the panic"));
    assert!(both_taken, "both readers are back in the pool");
    for (command, request) in valid_requests() {
        let body = InvokeBody::Json(json!({ REQUEST_ARGUMENT: request }));
        assert!(
            within_the_prompt_limit(&app, command, body).is_ok(),
            "{command}"
        );
    }
}

#[test]
fn before_the_index_opens_every_command_answers_unavailable() {
    let app = TestApp::new();
    for (command, request) in valid_requests() {
        assert_error(call(&app, command, request), ErrorKind::IndexUnavailable);
    }
}

#[test]
fn a_failed_start_gives_its_kind_to_every_command() {
    let cases = [
        (StartFailure::NoDataDir, ErrorKind::IndexUnusable),
        (StartFailure::NoHomeDir, ErrorKind::IndexSetupFailed),
    ];
    for (failure, kind) in cases {
        let app = TestApp::new();
        indexer::start(app.handle(), Err(failure));
        for (command, request) in valid_requests() {
            assert_error(call(&app, command, request), kind);
        }
    }
}

#[test]
fn an_index_that_fails_to_open_gives_the_kind_of_its_failure_to_every_command() {
    let app = TestApp::new();
    let home = Home::filled();
    // A file where the data directory goes: the index cannot be opened.
    std::fs::write(&home.data, "").expect("a file");
    home.start(&app);
    let events = app.events_to_the_end();
    assert_eq!(events.last().expect("an event")["phase"], "failed");
    for (command, request) in valid_requests() {
        assert_error(call(&app, command, request), ErrorKind::IndexUnusable);
    }
}

#[test]
fn an_empty_index_has_no_project_no_session_and_not_the_session_asked_for() {
    let app = TestApp::new();
    Home::empty().index(&app);
    assert!(projects(&app, None).is_empty());
    let page = sessions(&app, sessions_request(None, None, WHOLE_PAGE));
    assert_eq!(
        Value::Object(page),
        json!({"items": [], "next_cursor": null})
    );
    let request = session_request(&session_id(1), None, WHOLE_PAGE);
    assert_error(call(&app, GET_SESSION, request), ErrorKind::NotFound);
}

#[test]
fn the_project_list_has_a_row_for_each_project_with_its_count_of_sessions() {
    let (app, _home) = filled_app();
    let rows = projects(&app, None);
    let counts: Vec<(&str, u64)> = rows
        .iter()
        .map(|row| {
            let cwd = row["cwd"].as_str().expect("a working directory");
            (cwd, row["session_count"].as_u64().expect("a count"))
        })
        .collect();
    // The project of the latest session comes first.
    assert_eq!(counts, [(BETA.1, 1), (ALPHA.1, 3)]);
    let root = rows[0]["root"]["id"].as_i64().expect("a root");
    assert_eq!(projects(&app, Some(root)), rows);
    assert!(projects(&app, Some(ABSENT_ROOT)).is_empty());
}

#[test]
fn the_session_list_counts_the_sessions_of_every_project_and_of_one() {
    let (app, _home) = filled_app();
    let all = Value::Object(sessions(&app, sessions_request(None, None, WHOLE_PAGE)));
    let expected: Vec<Value> = (1..=4).rev().map(|n| json!(session_id(n))).collect();
    assert_eq!(ids_of(&all), expected);
    assert_eq!(all["next_cursor"], Value::Null);
    for row in projects(&app, None) {
        let page = sessions(&app, sessions_request(row["id"].as_i64(), None, WHOLE_PAGE));
        let count = row["session_count"].as_u64().expect("a count");
        assert_eq!(ids_of(&Value::Object(page)).len() as u64, count);
    }
}

#[test]
fn the_session_list_goes_page_by_page_with_its_cursor() {
    let (app, _home) = filled_app();
    let whole = Value::Object(sessions(&app, sessions_request(None, None, WHOLE_PAGE)));
    let seen = walk_pages(ids_of(&whole).len(), |cursor| {
        let request = sessions_request(None, cursor, 1);
        let page = Value::Object(sessions(&app, request.clone()));
        // The same cursor gives the same page again.
        assert_eq!(Value::Object(sessions(&app, request)), page);
        page
    });
    assert_eq!(seen, ids_of(&whole));
}

#[test]
fn a_session_gives_its_header_and_its_messages_page_by_page() {
    let (app, _home) = filled_app();
    let id = session_id(1);
    let view = session(&app, session_request(&id, None, WHOLE_PAGE));
    assert_eq!(view["header"]["id"], json!(id));
    assert_eq!(view["header"]["cwd"], json!(ALPHA.1));
    let whole = view["page"].clone();
    assert_eq!(ids_of(&whole).len(), MESSAGES);
    assert_eq!(whole["next_cursor"], Value::Null);
    let roles: Vec<&Value> = whole["items"]
        .as_array()
        .expect("messages")
        .iter()
        .map(|message| &message["role"])
        .collect();
    assert_eq!(roles, [&json!("user"), &json!("assistant"), &json!("user")]);
    let seen = walk_pages(ids_of(&whole).len(), |cursor| {
        session(&app, session_request(&id, cursor, 1))["page"].clone()
    });
    assert_eq!(seen, ids_of(&whole));
}

#[test]
fn the_limits_are_those_of_the_queries() {
    let (app, _home) = filled_app();
    let id = session_id(1);
    for (limit, max) in [(0, false), (1, true), (SESSION_PAGE_MAX, true)] {
        let answer = call(&app, LIST_SESSIONS, sessions_request(None, None, limit));
        assert_eq!(answer.is_ok(), max, "{limit}");
    }
    let over = sessions_request(None, None, SESSION_PAGE_MAX + 1);
    assert_error(call(&app, LIST_SESSIONS, over), ErrorKind::InvalidArgument);
    assert_error(
        call(&app, LIST_SESSIONS, sessions_request(None, None, 0)),
        ErrorKind::InvalidArgument,
    );
    for limit in [1, MESSAGE_PAGE_MAX] {
        session(&app, session_request(&id, None, limit));
    }
    for limit in [0, MESSAGE_PAGE_MAX + 1] {
        let answer = call(&app, GET_SESSION, session_request(&id, None, limit));
        assert_error(answer, ErrorKind::InvalidArgument);
    }
    let one = Value::Object(sessions(&app, sessions_request(None, None, 1)));
    assert_eq!(ids_of(&one).len(), 1);
}

#[test]
fn a_cursor_that_is_not_one_of_the_list_asked_for_is_refused() {
    let (app, _home) = filled_app();
    let id = session_id(1);
    let malformed = json!(format!("not a cursor {CANARY}"));
    let answer = call(
        &app,
        LIST_SESSIONS,
        sessions_request(None, Some(&malformed), 1),
    );
    assert_error(answer, ErrorKind::InvalidCursor);
    let answer = call(&app, GET_SESSION, session_request(&id, Some(&malformed), 1));
    assert_error(answer, ErrorKind::InvalidCursor);

    let first = sessions(&app, sessions_request(None, None, 1));
    let cursor = first["next_cursor"].clone();
    let alpha = projects(&app, None)[1]["id"].as_i64();
    let answer = call(
        &app,
        LIST_SESSIONS,
        sessions_request(alpha, Some(&cursor), 1),
    );
    assert_error(answer, ErrorKind::InvalidCursor);
    let answer = call(&app, GET_SESSION, session_request(&id, Some(&cursor), 1));
    assert_error(answer, ErrorKind::InvalidCursor);
}

#[test]
fn a_malformed_session_or_agent_id_is_an_invalid_argument_and_an_absent_one_not_found() {
    let (app, _home) = filled_app();
    for id in [
        "not-a-session",
        CANARY,
        "../00000000-0000-4000-8000-000000000001",
    ] {
        let answer = call(&app, GET_SESSION, session_request(id, None, 1));
        assert_error(answer, ErrorKind::InvalidArgument);
    }
    let too_long = "a".repeat(AGENT_ID_MAX_LEN + 1);
    for agent in ["../agent", "agent one", "agent.one", too_long.as_str()] {
        let mut request = session_request(&session_id(1), None, 1);
        request["agent_id"] = json!(agent);
        assert_error(call(&app, GET_SESSION, request), ErrorKind::InvalidArgument);
    }
    let absent = session_request(&session_id(ABSENT_SESSION), None, 1);
    assert_error(call(&app, GET_SESSION, absent), ErrorKind::NotFound);
}

#[test]
fn the_request_goes_under_its_name_and_a_field_its_type_lacks_is_refused() {
    let (app, home) = filled_app();
    for (command, request) in valid_requests() {
        assert!(call(&app, command, request.clone()).is_ok(), "{command}");
        let renamed = InvokeBody::Json(json!({ "query": request }));
        let answer = invoke_with(&app.window, command, renamed);
        assert_runtime_error(answer, command, UNKNOWN_KIND, home.temp.path());
        for field in ["day", "range", "branch", "anchor_uuid"] {
            let mut extended = request.clone();
            extended[field] = json!(CANARY);
            let answer = call(&app, command, extended);
            assert_runtime_error(answer, command, UNKNOWN_KIND, home.temp.path());
        }
        if let Value::Object(mut without_limit) = request
            && without_limit.remove("limit").is_some()
        {
            let answer = call(&app, command, Value::Object(without_limit));
            assert_runtime_error(answer, command, UNKNOWN_KIND, home.temp.path());
        }
    }
}

#[test]
fn the_commands_are_refused_to_a_window_the_capabilities_do_not_name() {
    let (app, home) = filled_app();
    let other = open_window(&app.app, OTHER_WINDOW_LABEL, app.web_data.path());
    for (command, request) in valid_requests() {
        let body = InvokeBody::Json(json!({ REQUEST_ARGUMENT: request.clone() }));
        let answer = invoke_with(&other, command, body);
        assert_runtime_error(answer, command, NOT_ALLOWED_KIND, home.temp.path());
        assert!(call(&app, command, request).is_ok(), "{command}");
    }
}

#[test]
fn a_query_that_panics_is_internal_and_its_message_is_not_in_the_answer() {
    let answer = tauri::async_runtime::block_on(run_query::<()>(|| panic!("{CANARY}")));
    assert_eq!(answer, Err(AppError::new(ErrorKind::Internal)));
    let text = serde_json::to_string(&answer).expect("the answer serializes");
    assert!(!text.contains(CANARY), "{text}");
}

#[test]
fn the_commands_answer_while_the_indexer_writes() {
    let app = TestApp::new();
    let home = Home::filled();
    // The first update of the indexing phase holds the indexer, the writer open,
    // until the test lets it go.
    let (entered, held) = mpsc::channel();
    let (release, released) = mpsc::channel::<()>();
    app.handle().listen_any(PROGRESS_EVENT, move |event| {
        if event.payload().contains("\"indexing\"") && entered.send(()).is_ok() {
            let _ = released.recv_timeout(INDEXING_LIMIT);
        }
    });
    home.start(&app);
    held.recv_timeout(INDEXING_LIMIT)
        .expect("the indexer enters the indexing phase");
    drop(held);
    for (command, request) in valid_requests() {
        let body = InvokeBody::Json(json!({ REQUEST_ARGUMENT: request }));
        let answer = within_the_prompt_limit(&app, command, body);
        // The pass has committed nothing yet: the session is not there.
        if command == GET_SESSION {
            assert_error(answer, ErrorKind::NotFound);
        } else {
            assert!(answer.is_ok(), "{command}: {answer:?}");
        }
    }
    let _ = release.send(());
    app.events_to_the_end();
    assert!(call(&app, GET_SESSION, session_request(&session_id(1), None, 1)).is_ok());
}

#[test]
fn more_calls_than_readers_wait_for_one_and_hold_no_other_call_up() {
    let (app, _home) = filled_app();
    let readers = app
        .handle()
        .state::<AppState>()
        .index()
        .readers()
        .expect("the readers");
    let held = [
        readers.get().expect("a reader"),
        readers.get().expect("a reader"),
    ];
    // More waiting calls than the async runtime has threads.
    let calls = 2 * thread::available_parallelism().map_or(1, usize::from) + 1;
    let (done, answers) = mpsc::channel();
    for _ in 0..calls {
        let (window, done) = (app.window.clone(), done.clone());
        thread::spawn(move || {
            let body = InvokeBody::Json(json!({ REQUEST_ARGUMENT: projects_request(None) }));
            let _ = done.send(invoke_with(&window, LIST_PROJECTS, body).is_ok());
        });
    }
    let status = within_the_prompt_limit(&app, STATUS_COMMAND, InvokeBody::default());
    assert!(status.is_ok());
    assert!(
        answers.try_recv().is_err(),
        "a call went past the held readers"
    );
    drop(held);
    for _ in 0..calls {
        let answered = answers
            .recv_timeout(INDEXING_LIMIT)
            .expect("every call answers once a reader is free");
        assert!(answered);
    }
}

/// Records how the working directory of a transcript reaches the window: the lists
/// carry it whole, however long it is, and the header of a session cuts it.
#[test]
fn a_long_working_directory_is_whole_in_the_lists_and_cut_in_the_header() {
    let app = TestApp::new();
    let home = Home::empty();
    let cwd = format!("/{}", "d".repeat(LONG_CWD - 1));
    home.write_session("-long", &cwd, 1);
    home.index(&app);
    let rows = projects(&app, None);
    assert_eq!(rows[0]["cwd"].as_str().map(str::len), Some(LONG_CWD));
    let page = sessions(&app, sessions_request(None, None, 1));
    assert_eq!(
        page["items"][0]["cwd"].as_str().map(str::len),
        Some(LONG_CWD)
    );
    let view = session(&app, session_request(&session_id(1), None, 1));
    let shown = view["header"]["cwd"].as_str().expect("a working directory");
    assert_eq!(shown.len(), HEADER_TEXT_MAX);
    assert!(cwd.starts_with(shown));
}

/// Calls each command down every path to an error, and to an answer, over transcripts
/// that hold [`CANARY`], and panics a job on its own and a query on the path of the
/// commands, in a copy of the test binary that has the panic hook of the application
/// and writes everything a test writes: the output holds the fixed line of a panic
/// twice, and neither the canary nor a panic message.
#[test]
fn the_output_of_the_process_holds_no_transcript_text_and_no_panic_message() {
    if std::env::var_os(COPY_VAR).is_some() {
        return calls_in_the_copy();
    }
    let home = tempfile::tempdir().expect("a temporary home");
    let mut copy = Command::new(std::env::current_exe().expect("the test binary"))
        .args([COPY_TEST, "--exact", "--nocapture", "--test-threads=1"])
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("HOME", home.path())
        .env(COPY_VAR, "1")
        .current_dir(home.path())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("the copy starts");
    let status = wait(&mut copy);
    let output = output_of(&mut copy);
    assert!(status.success(), "{output}");
    assert!(output.contains("1 passed"), "{output}");
    // One line for the panic of the job and one for that of the query of a command.
    assert_eq!(output.matches(panics::PANIC_LINE).count(), 2, "{output}");
    for text in [CANARY, "panicked", "JoinError"] {
        assert!(
            !output.contains(text),
            "the output holds {text:?}:\n{output}"
        );
    }
}

/// In the copy: the calls and the panic.
fn calls_in_the_copy() {
    panics::install_report();
    let (app, home) = filled_app();
    for (command, request) in valid_requests() {
        assert!(call(&app, command, request).is_ok(), "{command}");
    }
    let cursor = json!(CANARY);
    let errors = [
        (LIST_SESSIONS, sessions_request(None, Some(&cursor), 1)),
        (
            GET_SESSION,
            session_request(&session_id(1), Some(&cursor), 1),
        ),
        (GET_SESSION, session_request(CANARY, None, 1)),
        (
            GET_SESSION,
            session_request(&session_id(ABSENT_SESSION), None, 1),
        ),
        (LIST_SESSIONS, sessions_request(None, None, 0)),
    ];
    for (command, request) in errors {
        assert!(call(&app, command, request).is_err(), "{command}");
    }
    let mut extended = projects_request(None);
    extended["day"] = json!(CANARY);
    assert!(call(&app, LIST_PROJECTS, extended).is_err());
    let answer = tauri::async_runtime::block_on(run_query::<()>(|| panic!("{CANARY}")));
    assert_eq!(answer, Err(AppError::new(ErrorKind::Internal)));
    let state = app.handle().state::<AppState>();
    let answer =
        tauri::async_runtime::block_on(read_index::<()>(state.inner(), |_| panic!("{CANARY}")));
    assert_eq!(answer, Err(AppError::new(ErrorKind::Internal)));
    drop(home);
}
