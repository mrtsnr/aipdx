//! The indexing, its progress event, the status command and the exit as the window
//! sees them, on the mock runtime of Tauri with the capabilities and the command
//! manifest of the application. Every directory is a temporary one.

use std::collections::BTreeSet;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver};
use std::thread;
use std::time::{Duration, Instant};

use aipdx_core::dto::status::IndexStatus;
use aipdx_core::index::service::StartFailure;
use serde_json::{Map, Value};
use tauri::WebviewWindowBuilder;
use tauri::ipc::{CallbackFn, InvokeBody};
use tauri::test::{INVOKE_KEY, MockRuntime, get_ipc_response, mock_builder};
use tauri::webview::InvokeRequest;
use tauri::{App, AppHandle, Listener, Manager, RunEvent, Url, WebviewUrl, WebviewWindow};
use tempfile::TempDir;

use crate::indexer::{self, BuildKind, LaunchInputs, PROGRESS_EVENT};
use crate::state::AppState;
use crate::{MAIN_WINDOW_LABEL, configure, on_run_event};

mod environment;
mod history;

/// The IPC module of the frontend, which names the progress event it listens to.
const IPC_MODULE: &str = include_str!("../../src/lib/ipc.ts");
/// The generated types that the frontend reads the answers and the events as.
const STATUS_TYPE: &str = include_str!("../../src/lib/gen/IndexStatus.ts");
const PROGRESS_TYPE: &str = include_str!("../../src/lib/gen/IndexProgress.ts");
const PHASE_TYPE: &str = include_str!("../../src/lib/gen/IndexPhase.ts");
const ERROR_KIND_TYPE: &str = include_str!("../../src/lib/gen/ErrorKind.ts");
const ROOT_TYPE: &str = include_str!("../../src/lib/gen/RootRef.ts");
const PAGE_TYPE: &str = include_str!("../../src/lib/gen/Page.ts");
const SESSION_SUMMARY_TYPE: &str = include_str!("../../src/lib/gen/SessionSummary.ts");
const HEADER_TYPE: &str = include_str!("../../src/lib/gen/SessionHeader.ts");
const MESSAGE_TYPE: &str = include_str!("../../src/lib/gen/MessageView.ts");
const BLOCK_TYPE: &str = include_str!("../../src/lib/gen/BlockView.ts");
const ROLE_TYPE: &str = include_str!("../../src/lib/gen/Role.ts");
const BLOCK_KIND_TYPE: &str = include_str!("../../src/lib/gen/BlockKind.ts");
/// Where the IPC module declares the name of the progress event.
const EVENT_DECLARATION: &str = "const PROGRESS_EVENT = '";

/// The command the status bar calls.
const STATUS_COMMAND: &str = "index_status";
/// The origin of the bundled frontend on Linux.
const APP_ORIGIN: &str = "tauri://localhost";
/// A window that the capabilities of the application do not name.
const OTHER_WINDOW_LABEL: &str = "other";
/// The largest count the frontend takes: `Number.MAX_SAFE_INTEGER`.
const MAX_SAFE_INTEGER: u64 = (1 << 53) - 1;
/// How long the indexing of a few transcripts may take before a test fails.
const INDEXING_LIMIT: Duration = Duration::from_secs(30);
/// How long a call that must not wait for the indexer may take.
const PROMPT_LIMIT: Duration = Duration::from_secs(3);

/// An application on the mock runtime, with its main window and the progress events
/// it has sent, as the JSON text of their payloads.
struct TestApp {
    app: App<MockRuntime>,
    window: WebviewWindow<MockRuntime>,
    events: Receiver<String>,
    /// Where the windows keep their web data, in place of the data directory of the
    /// application in the home directory of the user.
    web_data: TempDir,
}

impl TestApp {
    fn new() -> Self {
        let app = configure(mock_builder())
            .build(tauri::generate_context!(test = true))
            .expect("the application builds");
        let web_data = tempfile::tempdir().expect("a temporary directory");
        let window = open_window(&app, MAIN_WINDOW_LABEL, web_data.path());
        let (sent, events) = mpsc::channel();
        app.listen_any(progress_event_of_the_frontend(), move |event| {
            // The test may be over: nothing reads the channel then.
            let _ = sent.send(event.payload().to_owned());
        });
        Self {
            app,
            window,
            events,
            web_data,
        }
    }

    fn handle(&self) -> &AppHandle<MockRuntime> {
        self.app.handle()
    }

    /// The answer of the status command, checked against the generated type.
    fn status(&self) -> Map<String, Value> {
        let answer = invoke(&self.window, STATUS_COMMAND).expect("the status command answers");
        let Value::Object(status) = answer else {
            panic!("the status is an object: {answer}");
        };
        assert_shape(&status, STATUS_TYPE);
        status
    }

    /// The payloads of the progress events up to the one that ends the indexing, each
    /// checked against the generated type.
    fn events_to_the_end(&self) -> Vec<Map<String, Value>> {
        let deadline = Instant::now() + INDEXING_LIMIT;
        let mut events = Vec::new();
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            let payload = self
                .events
                .recv_timeout(left)
                .expect("a progress event before the limit");
            let Ok(Value::Object(event)) = serde_json::from_str::<Value>(&payload) else {
                panic!("the payload is a JSON object: {payload}");
            };
            assert_shape(&event, PROGRESS_TYPE);
            let ended = matches!(event["phase"].as_str(), Some("ready" | "failed"));
            events.push(event);
            if ended {
                return events;
            }
        }
    }
}

/// A home directory with one transcript of one line in its default root, and a data
/// directory beside it, both temporary.
struct Dirs {
    _temp: TempDir,
    home: PathBuf,
    data: PathBuf,
}

impl Dirs {
    fn new() -> Self {
        let temp = tempfile::tempdir().expect("a temporary directory");
        let home = temp.path().join("home");
        let project = home.join(".claude").join("projects").join("-w");
        std::fs::create_dir_all(&project).expect("a project directory");
        let transcript = project.join("00000000-0000-4000-8000-000000000001.jsonl");
        let line = "{\"type\":\"user\",\"cwd\":\"/w\",\"timestamp\":\"2026-01-02T03:04:05Z\",\
                    \"message\":{\"content\":\"hello\"}}\n";
        std::fs::write(transcript, line).expect("a transcript");
        let data = temp.path().join("data");
        Self {
            _temp: temp,
            home,
            data,
        }
    }

    /// What a development build finds with these directories, `AIPDX_DEV_INDEX` set
    /// to `dev_index`.
    fn inputs(&self, dev_index: Option<&str>) -> LaunchInputs {
        LaunchInputs {
            data_dir: Some(self.data.clone()),
            home: Some(self.home.clone()),
            claude_config_dir: None,
            anthropic_config_dir: None,
            dev_index: dev_index.map(OsString::from),
        }
    }

    fn launch(&self, app: &TestApp, dev_index: Option<&str>) {
        let startup = indexer::startup(self.inputs(dev_index), BuildKind::Development);
        indexer::start(app.handle(), startup);
    }
}

#[test]
fn the_event_is_the_one_the_frontend_listens_to() {
    assert_eq!(PROGRESS_EVENT, progress_event_of_the_frontend());
}

#[test]
fn a_development_launch_with_the_variable_indexes_the_home_and_tells_the_window() {
    let app = TestApp::new();
    let dirs = Dirs::new();
    dirs.launch(&app, Some("1"));

    let events = app.events_to_the_end();
    let phases: Vec<&str> = events.iter().filter_map(|e| e["phase"].as_str()).collect();
    assert_eq!(phases.first(), Some(&"scanning"), "{phases:?}");
    assert_eq!(phases.last(), Some(&"ready"), "{phases:?}");
    let last = events.last().expect("an event");
    assert_eq!(last["files_done"], 1);
    assert_eq!(last["files_total"], 1);

    let status = state_status(app.handle());
    assert_eq!(status.files_done, 1);
    assert_eq!(status.roots.len(), 1);
    assert!(!status.readonly);
    assert!(dirs.data.join("index.db").is_file());
}

#[test]
fn a_development_launch_without_the_variable_opens_the_index_and_indexes_nothing() {
    let app = TestApp::new();
    let dirs = Dirs::new();
    dirs.launch(&app, None);

    let events = app.events_to_the_end();
    let phases: Vec<&str> = events.iter().filter_map(|e| e["phase"].as_str()).collect();
    assert_eq!(phases, ["ready"]);
    let status = state_status(app.handle());
    assert_eq!(status.files_total, 0);
    assert!(status.roots.is_empty());
    assert!(dirs.data.join("index.db").is_file());
}

#[test]
fn the_exit_cancels_the_indexing_and_does_not_wait_for_it() {
    let app = TestApp::new();
    let dirs = Dirs::new();
    // The first update holds the indexer thread until the test lets it go.
    let (entered, held) = mpsc::channel();
    let (release, released) = mpsc::channel::<()>();
    app.handle().listen_any(PROGRESS_EVENT, move |_| {
        if entered.send(()).is_ok() {
            let _ = released.recv_timeout(INDEXING_LIMIT);
        }
    });
    dirs.launch(&app, Some("1"));
    held.recv_timeout(INDEXING_LIMIT)
        .expect("the indexer sends its first update");
    // Only the first update is held: the later ones find the channel closed.
    drop(held);

    let handle = app.handle().clone();
    let (exited, exit_returned) = mpsc::channel();
    thread::spawn(move || {
        on_run_event(&handle, &RunEvent::Exit);
        let _ = exited.send(());
    });
    let waited = exit_returned.recv_timeout(PROMPT_LIMIT);
    let _ = release.send(());
    waited.expect("the exit returns while the indexer is held");

    let events = app.events_to_the_end();
    let last = events.last().expect("an event");
    assert_eq!(last["phase"], "ready");
    // The pass stopped before it planned the transcript that a launch indexes.
    assert_eq!(last["files_total"], 0);
    assert_eq!(state_status(app.handle()).files_done, 0);
}

#[test]
fn the_status_command_answers_before_the_launch() {
    let app = TestApp::new();
    let status = app.status();
    assert_eq!(status["phase"], "starting");
    assert_eq!(status["failure"], Value::Null);
    assert_eq!(status["readonly"], false);
}

#[test]
fn the_status_command_answers_what_the_indexer_keeps() {
    let app = TestApp::new();
    let dirs = Dirs::new();
    dirs.launch(&app, Some("1"));
    app.events_to_the_end();

    let status = app.status();
    assert_eq!(status["phase"], "ready");
    assert_eq!(status["files_done"], 1);
    let kept = serde_json::to_value(state_status(app.handle())).expect("the status serializes");
    assert_eq!(Value::Object(status), kept);
}

#[test]
fn a_failure_to_start_gives_its_kind_and_no_message() {
    let cases = [
        (StartFailure::NoDataDir, "index.unusable"),
        (StartFailure::NoHomeDir, "index.setup_failed"),
    ];
    for (failure, kind) in cases {
        let app = TestApp::new();
        indexer::start(app.handle(), Err(failure));
        let status = app.status();
        assert_eq!(status["phase"], "failed", "{failure:?}");
        assert_eq!(status["failure"], kind, "{failure:?}");
    }
}

#[test]
fn a_launch_without_a_home_directory_fails_with_setup_failed() {
    let app = TestApp::new();
    let dirs = Dirs::new();
    let inputs = LaunchInputs {
        home: None,
        ..dirs.inputs(Some("1"))
    };
    indexer::start(
        app.handle(),
        indexer::startup(inputs, BuildKind::Development),
    );
    let status = app.status();
    assert_eq!(status["phase"], "failed");
    assert_eq!(status["failure"], "index.setup_failed");
    assert!(!dirs.data.exists());
}

#[test]
fn the_status_command_is_refused_to_a_window_the_capabilities_do_not_name() {
    let app = TestApp::new();
    let other = open_window(&app.app, OTHER_WINDOW_LABEL, app.web_data.path());
    let refusal = invoke(&other, STATUS_COMMAND).expect_err("the call is refused");
    assert!(refusal.to_string().contains("not allowed"), "{refusal}");
    app.status();
}

/// Opens a window labelled `label` on the bundled frontend, with its web data in
/// `web_data`: without one, Tauri creates the data directory of the application in
/// the home directory of the user for it.
fn open_window(app: &App<MockRuntime>, label: &str, web_data: &Path) -> WebviewWindow<MockRuntime> {
    WebviewWindowBuilder::new(app, label, WebviewUrl::default())
        .data_directory(web_data.to_path_buf())
        .build()
        .expect("the window opens")
}

/// Calls `command` from `window` without arguments, as the frontend does from the
/// bundled origin.
fn invoke(window: &WebviewWindow<MockRuntime>, command: &str) -> Result<Value, Value> {
    invoke_with(window, command, InvokeBody::default())
}

/// Calls `command` from `window` with the arguments `body`, as the frontend does from
/// the bundled origin.
fn invoke_with(
    window: &WebviewWindow<MockRuntime>,
    command: &str,
    body: InvokeBody,
) -> Result<Value, Value> {
    let request = InvokeRequest {
        cmd: command.to_owned(),
        callback: CallbackFn(0),
        error: CallbackFn(1),
        url: Url::parse(APP_ORIGIN).expect("the origin is a URL"),
        body,
        headers: tauri::http::HeaderMap::default(),
        invoke_key: INVOKE_KEY.to_owned(),
    };
    get_ipc_response(window, request).map(|body| body.deserialize().expect("a JSON answer"))
}

/// The status of the index, as the state of the application holds it.
fn state_status(app: &AppHandle<MockRuntime>) -> IndexStatus {
    app.state::<AppState>().index().status()
}

/// The name of the progress event, as the IPC module of the frontend declares it.
fn progress_event_of_the_frontend() -> &'static str {
    let start = IPC_MODULE
        .find(EVENT_DECLARATION)
        .expect("the IPC module declares the progress event")
        + EVENT_DECLARATION.len();
    let rest = &IPC_MODULE[start..];
    &rest[..rest.find('\'').expect("the name ends")]
}

/// Checks that `value` has exactly the fields of the generated type `ts`, each of the
/// type the frontend reads it as.
fn assert_shape(value: &Map<String, Value>, ts: &str) {
    assert_generic_shape(value, ts, None);
}

/// Checks `value` as [`assert_shape`] does, the type parameter `T` of the generic type
/// `ts` being `argument`.
fn assert_generic_shape(value: &Map<String, Value>, ts: &str, argument: Option<&str>) {
    let fields = fields_of(ts);
    let names: BTreeSet<&str> = fields.iter().map(|(name, _)| name.as_str()).collect();
    let keys: BTreeSet<&str> = value.keys().map(String::as_str).collect();
    assert_eq!(keys, names, "{value:?}");
    for (name, ty) in &fields {
        let ty = match argument {
            Some(argument) => ty.replace("<T>", &format!("<{argument}>")),
            None => ty.clone(),
        };
        assert_of_type(&value[name], &ty, name);
    }
}

/// Checks that `value` is of the generated field type `ty`.
fn assert_of_type(value: &Value, ty: &str, name: &str) {
    if ty == "Retention | null" {
        // No value of the retention rule exists: the field is always null.
        assert!(value.is_null(), "field {name} of type {ty}: {value}");
        return;
    }
    if let Some(ty) = ty.strip_suffix(" | null") {
        if !value.is_null() {
            assert_of_type(value, ty, name);
        }
        return;
    }
    if let Some(item) = ty.strip_prefix("Array<").and_then(|t| t.strip_suffix('>')) {
        let items = value.as_array();
        assert!(items.is_some(), "field {name} of type {ty}: {value}");
        for each in items.into_iter().flatten() {
            assert_of_type(each, item, name);
        }
        return;
    }
    if let Some(item) = ty.strip_prefix("Page<").and_then(|t| t.strip_suffix('>')) {
        assert_generic_shape(object_of(value, name), PAGE_TYPE, Some(item));
        return;
    }
    let object = match ty {
        "RootRef" => Some(ROOT_TYPE),
        "SessionSummary" => Some(SESSION_SUMMARY_TYPE),
        "SessionHeader" => Some(HEADER_TYPE),
        "MessageView" => Some(MESSAGE_TYPE),
        "BlockView" => Some(BLOCK_TYPE),
        _ => None,
    };
    if let Some(ts) = object {
        assert_shape(object_of(value, name), ts);
        return;
    }
    let fits = match ty {
        "number" => value
            .as_u64()
            .is_some_and(|count| count <= MAX_SAFE_INTEGER),
        "boolean" => value.is_boolean(),
        "string" | "ShownText" | "Cursor" => value.is_string(),
        "IndexPhase" => member_of(value, PHASE_TYPE),
        "ErrorKind" => member_of(value, ERROR_KIND_TYPE),
        "Role" => member_of(value, ROLE_TYPE),
        "BlockKind" => member_of(value, BLOCK_KIND_TYPE),
        other => panic!("field {name} has a type the test does not know: {other}"),
    };
    assert!(fits, "field {name} of type {ty}: {value}");
}

/// `value` as an object, which the field `name` must be.
fn object_of<'a>(value: &'a Value, name: &str) -> &'a Map<String, Value> {
    let Value::Object(object) = value else {
        panic!("field {name} is an object: {value}");
    };
    object
}

/// Whether `value` is a string member of the generated union type `ts`.
fn member_of(value: &Value, ts: &str) -> bool {
    value
        .as_str()
        .is_some_and(|member| members_of(ts).contains(member))
}

/// The fields of a generated object type, with their types, in order.
fn fields_of(ts: &str) -> Vec<(String, String)> {
    ts.lines()
        .map(str::trim)
        .filter(|line| !line.starts_with(['*', '/']))
        .filter_map(|line| line.split_once(": "))
        .filter(|(name, _)| {
            !name.is_empty() && name.bytes().all(|b| b.is_ascii_lowercase() || b == b'_')
        })
        .map(|(name, ty)| {
            let ty = ty.trim_end_matches([' ', ',', '}', ';']);
            (name.to_owned(), ty.to_owned())
        })
        .collect()
}

/// The string members of a generated union type.
fn members_of(ts: &str) -> BTreeSet<&str> {
    let union = ts
        .lines()
        .find(|line| line.starts_with("export type "))
        .expect("the type is declared");
    union.split('"').skip(1).step_by(2).collect()
}

#[test]
fn both_kinds_of_build_register_their_commands_through_the_one_list() {
    let source = include_str!("lib.rs");
    assert_eq!(source.matches("generate_handler!").count(), 1, "one list");
    assert_eq!(
        source.matches(".invoke_handler(command_handler![").count(),
        2,
        "the debug and the release handler both take it"
    );
}
