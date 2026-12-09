//! Tauri adapter: plugin registration, the main window and the application entry point.

// Declared in Cargo.toml ahead of their first callers (opening links and revealing
// files). These lines only keep cargo's unused-dependency warning quiet until then;
// remove each one when its crate gets a real use.
#[cfg(target_os = "linux")]
use ashpd as _;
// The smoke report, the only caller of the core crate so far, is not compiled into
// release builds; remove this line once a command of every build calls into the core.
#[cfg(not(debug_assertions))]
use aipdx_core as _;
use tauri::{AppHandle, Builder, Context, Manager, Wry};
use tauri_plugin_opener as _;

pub mod commands;
pub mod identity;
#[cfg(target_os = "linux")]
pub mod render;
pub mod window;

/// Label of the only application window.
const MAIN_WINDOW_LABEL: &str = "main";

/// Builds and runs the Tauri application with the given context.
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
            window::create_main_window(app.handle(), MAIN_WINDOW_LABEL)?;
            Ok(())
        });
    register_commands(builder)
        .run(context)
        .expect("error while running the Tauri application");
}

/// Brings the existing main window to the front when a second instance starts.
fn focus_main_window(app: &AppHandle) {
    let Some(window) = app.get_webview_window(MAIN_WINDOW_LABEL) else {
        return;
    };
    // Best effort: a window manager may refuse either request; nothing to recover.
    let _ = window.unminimize();
    let _ = window.set_focus();
}

/// Registers the command handlers. The smoke report is a debug build tool.
#[cfg(debug_assertions)]
fn register_commands(builder: Builder<Wry>) -> Builder<Wry> {
    builder.invoke_handler(tauri::generate_handler![commands::smoke::smoke_info])
}

/// Release builds have no command yet: the default handler rejects every call as not found.
#[cfg(not(debug_assertions))]
fn register_commands(builder: Builder<Wry>) -> Builder<Wry> {
    builder
}
