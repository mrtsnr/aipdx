//! Main window construction with the navigation, new window, download and
//! response header locks.

use tauri::http::header::{CONTENT_SECURITY_POLICY, HeaderValue};
use tauri::http::{Request, Response};
use tauri::utils::config::WindowConfig;
use tauri::webview::NewWindowResponse;
use tauri::{AppHandle, Url, WebviewWindowBuilder};

/// Origin of the bundled frontend on Linux and macOS.
const BUNDLED_ORIGIN_CUSTOM_SCHEME: &str = "tauri://localhost";

/// Origin of the bundled frontend on Windows. The `http` form is pinned by
/// `useHttpsScheme: false`; the `https` form would send IPC calls to an origin the
/// content security policy does not allow.
const BUNDLED_ORIGIN_WINDOWS: &str = "http://tauri.localhost";

/// Policy for responses that carry no policy of their own, such as module workers
/// and the script chunks they import. Workers do not inherit the policy of the
/// page that starts them, so without this header they could reach the network.
const FALLBACK_CSP: &str = "default-src 'none'; script-src 'self'";

/// Errors raised while creating the main window.
#[derive(Debug)]
pub enum WindowError {
    /// The configuration has no window with the expected label.
    MissingConfig,
    /// Development builds need `build.devUrl` to know the allowed origin.
    MissingDevUrl,
    /// Tauri refused to create the window.
    Tauri(tauri::Error),
}

impl std::fmt::Display for WindowError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::MissingConfig => f.write_str("the main window is missing from the configuration"),
            Self::MissingDevUrl => f.write_str("development builds need build.devUrl"),
            Self::Tauri(error) => write!(f, "failed to create the main window: {error}"),
        }
    }
}

impl std::error::Error for WindowError {}

/// Creates the main window from its configuration entry, locked to the origin
/// the application itself is served from.
///
/// # Errors
///
/// Fails when the window configuration or the development URL is missing, or
/// when Tauri cannot create the window.
pub fn create_main_window(app: &AppHandle, label: &str) -> Result<(), WindowError> {
    let config = main_window_config(app, label)?;
    let allowed = app_origin(app)?;
    WebviewWindowBuilder::from_config(app, &config)
        .map_err(WindowError::Tauri)?
        .on_navigation(move |url| same_origin(url.as_str(), &allowed))
        .on_new_window(|_, _| NewWindowResponse::Deny)
        .on_download(|_, _| false)
        .on_web_resource_request(add_csp_if_missing)
        .build()
        .map_err(WindowError::Tauri)?;
    Ok(())
}

/// Reports whether `candidate` has exactly the scheme, host and port of `allowed`.
///
/// Origins are compared field by field because [`Url::origin`] is opaque for
/// custom schemes such as `tauri:`, and two opaque origins never compare equal.
/// A candidate that does not parse is rejected.
#[must_use]
pub fn same_origin(candidate: &str, allowed: &Url) -> bool {
    let Ok(candidate) = Url::parse(candidate) else {
        return false;
    };
    candidate.scheme() == allowed.scheme()
        && candidate.host() == allowed.host()
        && candidate.port_or_known_default() == allowed.port_or_known_default()
}

/// Adds [`FALLBACK_CSP`] to a response without a content security policy and
/// leaves a response that already has one, such as an HTML page, unchanged.
pub fn add_csp_if_missing<B>(_request: Request<Vec<u8>>, response: &mut Response<B>) {
    response
        .headers_mut()
        .entry(CONTENT_SECURITY_POLICY)
        .or_insert(HeaderValue::from_static(FALLBACK_CSP));
}

/// Finds the configuration entry of the window with the given label.
fn main_window_config(app: &AppHandle, label: &str) -> Result<WindowConfig, WindowError> {
    app.config()
        .app
        .windows
        .iter()
        .find(|window| window.label == label)
        .cloned()
        .ok_or(WindowError::MissingConfig)
}

/// Origin the running binary is served from.
fn app_origin(app: &AppHandle) -> Result<Url, WindowError> {
    allowed_origin(
        tauri::is_dev(),
        app.config().build.dev_url.as_ref(),
        cfg!(windows),
    )
}

/// Origin the window may navigate to: the development server when the frontend
/// is loaded from it, the bundled frontend of the platform otherwise. A
/// configured `dev_url` never widens a bundled build.
fn allowed_origin(
    loads_dev_server: bool,
    dev_url: Option<&Url>,
    windows: bool,
) -> Result<Url, WindowError> {
    if loads_dev_server {
        return dev_url.cloned().ok_or(WindowError::MissingDevUrl);
    }
    let origin = if windows {
        BUNDLED_ORIGIN_WINDOWS
    } else {
        BUNDLED_ORIGIN_CUSTOM_SCHEME
    };
    Ok(Url::parse(origin).expect("the bundled origin is a valid URL"))
}

#[cfg(test)]
mod tests {
    use std::borrow::Cow;

    use super::*;

    /// Development server origin, as in `build.devUrl`.
    const DEV_ORIGIN: &str = "http://localhost:1420";

    fn origin(raw: &str) -> Url {
        Url::parse(raw).expect("test origin parses")
    }

    #[test]
    fn dev_server_builds_allow_the_dev_url_on_every_platform() {
        let dev_url = origin(DEV_ORIGIN);
        for windows in [false, true] {
            let allowed = allowed_origin(true, Some(&dev_url), windows).expect("dev origin");
            assert_eq!(allowed, origin("http://localhost:1420"));
        }
    }

    #[test]
    fn dev_server_builds_need_a_dev_url() {
        assert!(matches!(
            allowed_origin(true, None, false),
            Err(WindowError::MissingDevUrl)
        ));
    }

    #[test]
    fn bundled_builds_allow_the_platform_origin_and_never_the_dev_url() {
        let dev_url = origin(DEV_ORIGIN);
        for dev_url in [Some(&dev_url), None] {
            let unix = allowed_origin(false, dev_url, false).expect("bundled origin");
            assert_eq!(unix, origin("tauri://localhost"));
            let windows = allowed_origin(false, dev_url, true).expect("bundled origin");
            assert_eq!(windows, origin("http://tauri.localhost"));
        }
    }

    #[test]
    fn custom_scheme_origin_allows_only_itself() {
        let allowed = origin(BUNDLED_ORIGIN_CUSTOM_SCHEME);
        assert!(same_origin("tauri://localhost", &allowed));
        assert!(same_origin("tauri://localhost/index.html#/days", &allowed));
        assert!(!same_origin("tauri://evil/", &allowed));
        assert!(!same_origin("tauri://localhost.evil.example/", &allowed));
        assert!(!same_origin("https://localhost/", &allowed));
        assert!(!same_origin("http://tauri.localhost/", &allowed));
    }

    #[test]
    fn windows_origin_allows_only_itself() {
        let allowed = origin(BUNDLED_ORIGIN_WINDOWS);
        assert!(same_origin("http://tauri.localhost/", &allowed));
        assert!(same_origin(
            "http://tauri.localhost/assets/app.js?v=1",
            &allowed
        ));
        assert!(!same_origin("https://tauri.localhost/", &allowed));
        assert!(!same_origin("http://tauri.localhost:8080/", &allowed));
        assert!(!same_origin(
            "http://tauri.localhost.evil.example/",
            &allowed
        ));
        assert!(!same_origin("http://evil.example/", &allowed));
        assert!(!same_origin("tauri://localhost/", &allowed));
    }

    #[test]
    fn dev_origin_allows_only_the_dev_server() {
        let allowed = origin(DEV_ORIGIN);
        assert!(same_origin("http://localhost:1420/", &allowed));
        assert!(same_origin("http://localhost:1420/src/main.ts", &allowed));
        assert!(!same_origin("http://localhost:1421/", &allowed));
        assert!(!same_origin("http://localhost/", &allowed));
        assert!(!same_origin("http://127.0.0.1:1420/", &allowed));
        assert!(!same_origin("https://localhost:1420/", &allowed));
        assert!(!same_origin("http://evil.example:1420/", &allowed));
    }

    #[test]
    fn unparsable_urls_are_rejected() {
        let allowed = origin(BUNDLED_ORIGIN_CUSTOM_SCHEME);
        for candidate in [
            "",
            "localhost",
            "not a url",
            "http://[::1",
            "tauri://local host/",
        ] {
            assert!(
                !same_origin(candidate, &allowed),
                "{candidate:?} was allowed"
            );
        }
    }

    #[test]
    fn fallback_policy_is_added_to_responses_without_one() {
        let mut response = Response::new(Cow::Borrowed(&b"self.onmessage = () => {};"[..]));
        add_csp_if_missing(Request::new(Vec::new()), &mut response);
        assert_eq!(
            response.headers().get(CONTENT_SECURITY_POLICY),
            Some(&HeaderValue::from_static(FALLBACK_CSP))
        );
    }

    #[test]
    fn existing_policy_is_kept() {
        let page_policy = "default-src 'none'; script-src 'self'; worker-src 'self'";
        let mut response = Response::builder()
            .header(CONTENT_SECURITY_POLICY, page_policy)
            .body(Cow::Borrowed(&b"<!doctype html>"[..]))
            .expect("test response builds");
        add_csp_if_missing(Request::new(Vec::new()), &mut response);
        let policies: Vec<_> = response
            .headers()
            .get_all(CONTENT_SECURITY_POLICY)
            .iter()
            .collect();
        assert_eq!(policies, [&HeaderValue::from_static(page_policy)]);
    }
}
