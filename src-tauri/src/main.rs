// Prevents an additional console window on Windows in release builds.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::process::ExitCode;

fn main() -> ExitCode {
    #[cfg(target_os = "linux")]
    apply_render_overrides();

    #[cfg_attr(not(debug_assertions), allow(unused_mut))]
    let mut context = tauri::generate_context!();

    // Debug builds always use the separate development identity and data directory,
    // with or without the development configuration file.
    #[cfg(debug_assertions)]
    if let Err(error) =
        aipdx_lib::identity::enforce_dev_identifier(&mut context.config_mut().identifier)
    {
        eprintln!("{error}");
        return ExitCode::FAILURE;
    }

    aipdx_lib::run(context);
    ExitCode::SUCCESS
}

/// Sets the WebKitGTK rendering workarounds chosen for this machine.
#[cfg(target_os = "linux")]
fn apply_render_overrides() {
    for (name, value) in aipdx_lib::render::system_overrides() {
        // SAFETY: this runs first in `main`, before Tauri, GTK or any other code
        // starts a thread, so nothing reads the environment concurrently.
        unsafe { std::env::set_var(name, value) };
    }
}
