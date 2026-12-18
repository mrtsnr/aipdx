// Prevents an additional console window on Windows in release builds.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::process::ExitCode;

fn main() -> ExitCode {
    // Before any thread starts: every file and directory the process creates from now
    // on is closed to the group and to others.
    aipdx_core::index::fsmode::restrict_umask();
    // Before any thread starts as well: a panic writes a fixed line, never its message,
    // which can hold a path or the text of a transcript.
    aipdx_lib::panics::install_report();

    #[cfg(target_os = "linux")]
    apply_render_overrides();

    let mut context = tauri::generate_context!();

    // Debug builds and builds that load the development server always use the
    // separate development identity and data directory, with or without the
    // development configuration file and whatever the Cargo profile.
    if aipdx_lib::identity::binary_requires_dev_identity()
        && let Err(error) =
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
    let overrides = aipdx_lib::render::system_overrides();
    for item in &overrides {
        // SAFETY: this runs first in `main`, before Tauri, GTK or any other code
        // starts a thread, so nothing reads the environment concurrently.
        unsafe { std::env::set_var(item.name, item.value) };
    }
    if let Some(notice) = aipdx_lib::render::replaced_values_notice(&overrides) {
        eprintln!("{notice}");
    }
}
