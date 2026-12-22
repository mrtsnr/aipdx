/// Application commands exposed to the webview. Every entry also needs an
/// `allow-<command>` permission in `capabilities/default.json`.
///
/// The list is the same for every profile, so the permission set does not depend on
/// the build. A debug-only command is declared here as well; release builds simply
/// do not register its handler, and a call to it is rejected as not found.
const APP_COMMANDS: &[&str] = &[
    "get_session",
    "index_status",
    "list_projects",
    "list_sessions",
    "smoke_info",
];

fn main() {
    let manifest = tauri_build::AppManifest::new().commands(APP_COMMANDS);
    tauri_build::try_build(tauri_build::Attributes::new().app_manifest(manifest))
        .expect("failed to run the Tauri build script");
}
