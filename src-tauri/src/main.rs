// Prevents an additional console window on Windows in release builds.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::process::ExitCode;

fn main() -> ExitCode {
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
