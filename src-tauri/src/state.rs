//! What the application keeps for its whole life and shares with every command.

use std::sync::Arc;

use aipdx_core::index::service::IndexService;

/// The state that the builder hands to Tauri before anything starts, so that every
/// command finds it, even one called before the indexing is launched.
pub struct AppState {
    index: Arc<IndexService>,
}

impl AppState {
    /// A state whose index is not open yet: its status is `starting`.
    #[must_use]
    pub fn new() -> Self {
        Self {
            index: Arc::new(IndexService::new()),
        }
    }

    /// The index service: its status, its readers and the indexing that runs.
    #[must_use]
    pub const fn index(&self) -> &Arc<IndexService> {
        &self.index
    }
}

impl Default for AppState {
    fn default() -> Self {
        Self::new()
    }
}
