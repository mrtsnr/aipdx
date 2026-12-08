//! Tauri adapter: plugin registration, the main window and the application entry point.

// Linked ahead of their first callers (commands, opening links and revealing files)
// so the dependency graph and its supply-chain checks already cover them.
use aipdx_core as _;
#[cfg(target_os = "linux")]
use ashpd as _;
use tauri::{AppHandle, Context, Manager};
use tauri_plugin_opener as _;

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
    tauri::Builder::default()
        // Registered first so a second launch is handed over before anything else starts.
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            focus_main_window(app);
        }))
        .plugin(tauri_plugin_dialog::init())
        .setup(|app| {
            window::create_main_window(app.handle(), MAIN_WINDOW_LABEL)?;
            Ok(())
        })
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
