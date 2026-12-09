/// Application commands exposed to the webview. Every entry also needs an
/// `allow-<command>` permission in `capabilities/default.json`.
const APP_COMMANDS: &[&str] = &[];

fn main() {
    let manifest = tauri_build::AppManifest::new().commands(APP_COMMANDS);
    tauri_build::try_build(tauri_build::Attributes::new().app_manifest(manifest))
        .expect("failed to run the Tauri build script");
}
