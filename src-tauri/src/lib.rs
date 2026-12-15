//! Tauri adapter: plugin registration, the main window, the index and the application
//! entry point.

// Declared in Cargo.toml ahead of their first callers (opening links and revealing
// files). These lines only keep cargo's unused-dependency warning quiet until then;
// remove each one when its crate gets a real use.
#[cfg(target_os = "linux")]
use ashpd as _;
use tauri::{AppHandle, Builder, Context, Manager, RunEvent, Runtime};
use tauri_plugin_opener as _;

use crate::state::AppState;

pub mod commands;
pub mod identity;
pub mod indexer;
pub mod panics;
#[cfg(target_os = "linux")]
pub mod render;
pub mod state;
pub mod window;

/// Label of the only application window.
const MAIN_WINDOW_LABEL: &str = "main";

/// Builds and runs the Tauri application with the given context.
///
/// The indexing starts before the main window and is not waited for when the
/// application exits.
///
/// # Panics
///
/// Panics when the Tauri runtime fails to start.
pub fn run(context: Context) {
    let builder = tauri::Builder::default()
        // Registered first so a second launch is handed over before anything else starts.
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            focus_main_window(app);
        }))
        .plugin(tauri_plugin_dialog::init())
        .setup(|app| {
            indexer::launch(app.handle());
            window::create_main_window(app.handle(), MAIN_WINDOW_LABEL)?;
            Ok(())
        });
    configure(builder)
        .build(context)
        .expect("error while building the Tauri application")
        .run(|app, event| on_run_event(app, &event));
}

/// Hands the application state to Tauri and registers the commands, so that a command
/// never runs without the state.
fn configure<R: Runtime>(builder: Builder<R>) -> Builder<R> {
    register_commands(builder.manage(AppState::new()))
}

/// Asks the indexing to stop when the application exits, without waiting for it.
fn on_run_event<R: Runtime>(app: &AppHandle<R>, event: &RunEvent) {
    if matches!(event, RunEvent::Exit) {
        indexer::stop(app);
    }
}

/// Brings the existing main window to the front when a second instance starts.
fn focus_main_window<R: Runtime>(app: &AppHandle<R>) {
    let Some(window) = app.get_webview_window(MAIN_WINDOW_LABEL) else {
        return;
    };
    // Best effort: a window manager may refuse either request; nothing to recover.
    let _ = window.unminimize();
    let _ = window.set_focus();
}

/// Registers the command handlers. The smoke report is a debug build tool.
#[cfg(debug_assertions)]
fn register_commands<R: Runtime>(builder: Builder<R>) -> Builder<R> {
    builder.invoke_handler(tauri::generate_handler![
        commands::status::index_status,
        commands::smoke::smoke_info,
    ])
}

/// Registers the command handlers of release builds: the list above without the smoke
/// report, as the macro takes no conditional entries.
#[cfg(not(debug_assertions))]
fn register_commands<R: Runtime>(builder: Builder<R>) -> Builder<R> {
    builder.invoke_handler(tauri::generate_handler![commands::status::index_status])
}

#[cfg(all(test, target_os = "linux"))]
mod tests;
