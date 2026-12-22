//! Commands the webview may call. Each one is also listed in `build.rs` and allowed in
//! `capabilities/default.json`; its result type lives in `aipdx_core::dto`.

pub mod history;
#[cfg(debug_assertions)]
pub mod smoke;
pub mod status;
