//! Environment report for the smoke test page. Compiled and registered in debug builds
//! only; a release build rejects the call as an unknown command.

use aipdx_core::dto::smoke::SmokeInfo;
use tauri::{AppHandle, Manager, Runtime};

/// Reported where the web engine version cannot be read.
const UNKNOWN_WEBKIT_VERSION: &str = "unknown";

/// Reports the web engine version, the application identifier in effect and the data
/// directory, so a debug build can show that it runs under the development identity.
///
/// # Errors
///
/// Fails when the platform has no application data directory.
#[tauri::command]
pub async fn smoke_info<R: Runtime>(app: AppHandle<R>) -> tauri::Result<SmokeInfo> {
    let data_dir = app.path().app_data_dir()?;
    Ok(SmokeInfo {
        webkit_version: webkit_version(),
        identifier: app.config().identifier.clone(),
        data_dir: data_dir.display().to_string(),
    })
}

/// Version of the linked WebKit, read from the library itself.
#[cfg(any(target_os = "linux", target_os = "macos"))]
fn webkit_version() -> String {
    tauri::webview_version().unwrap_or_else(|_| UNKNOWN_WEBKIT_VERSION.to_owned())
}

/// The Windows web engine is not WebKit.
#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn webkit_version() -> String {
    UNKNOWN_WEBKIT_VERSION.to_owned()
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::webkit_version;

    #[test]
    fn reads_a_numeric_version_from_webkitgtk() {
        let version = webkit_version();
        let parts: Vec<&str> = version.split('.').collect();
        assert_eq!(parts.len(), 3, "{version}");
        assert!(
            parts
                .iter()
                .all(|part| !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit())),
            "{version}"
        );
    }
}
