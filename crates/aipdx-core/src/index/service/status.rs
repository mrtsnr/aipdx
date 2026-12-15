//! The state of the indexing, kept for the callers of the service while the indexer
//! thread changes it.

use std::sync::{Mutex, MutexGuard, PoisonError};

use crate::dto::error::ErrorKind;
use crate::dto::status::{IndexPhase, IndexProgress, IndexStatus};
use crate::index::query::StoredStatus;
use crate::index::write::PassProgress;

#[cfg(test)]
mod tests;

/// What the indexing is doing; the reason comes with the failed stage only, so no other
/// stage can carry one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stage {
    /// The index is being opened.
    Starting,
    /// The roots are being resolved and the pass is planned.
    Scanning,
    /// The pass reads transcripts.
    Indexing,
    /// The index can be read; it may be behind the transcripts.
    Ready,
    /// The indexing stopped, for the reason given.
    Failed(ErrorKind),
}

impl Stage {
    /// The phase that the frontend sees.
    pub const fn phase(self) -> IndexPhase {
        match self {
            Self::Starting => IndexPhase::Starting,
            Self::Scanning => IndexPhase::Scanning,
            Self::Indexing => IndexPhase::Indexing,
            Self::Ready => IndexPhase::Ready,
            Self::Failed(_) => IndexPhase::Failed,
        }
    }

    /// Why the indexing stopped: set in the failed stage only.
    pub const fn failure(self) -> Option<ErrorKind> {
        match self {
            Self::Failed(kind) => Some(kind),
            Self::Starting | Self::Scanning | Self::Indexing | Self::Ready => None,
        }
    }

    /// Whether the indexing may go from this stage to `next`: from starting to
    /// scanning, from scanning to indexing, and from each of the three to ready or
    /// failed. Ready and failed are final.
    pub const fn may_become(self, next: Self) -> bool {
        use IndexPhase::{Failed, Indexing, Ready, Scanning, Starting};
        matches!(
            (self.phase(), next.phase()),
            (Starting, Scanning | Ready | Failed)
                | (Scanning, Indexing | Ready | Failed)
                | (Indexing, Ready | Failed)
        )
    }
}

/// What a change of the counts of the pass tells the frontend.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Update {
    /// The phase and counts after the change.
    pub progress: IndexProgress,
    /// Whether the change entered another phase.
    pub entered: bool,
}

/// The state that the indexer thread changes and every caller reads, behind one lock
/// held only to read or assign its fields.
pub struct StatusCell(Mutex<State>);

/// The fields behind the lock of a [`StatusCell`].
struct State {
    stage: Stage,
    progress: PassProgress,
    readonly: bool,
    stored: StoredStatus,
    /// Why the last attempt to open the index failed, while there are no readers.
    open_error: Option<ErrorKind>,
}

impl StatusCell {
    /// The state of an index not opened yet: starting, no counts, no roots.
    pub fn new() -> Self {
        Self(Mutex::new(State {
            stage: Stage::Starting,
            progress: PassProgress::default(),
            readonly: false,
            stored: StoredStatus {
                roots: Vec::new(),
                db_bytes: 0,
            },
            open_error: None,
        }))
    }

    /// Moves to `stage` when the stage it is in may become it (see
    /// [`Stage::may_become`]), and returns what to tell the frontend then; `None`, and
    /// no change, otherwise.
    pub fn enter(&self, stage: Stage) -> Option<IndexProgress> {
        let mut state = self.lock();
        if !state.stage.may_become(stage) {
            return None;
        }
        state.stage = stage;
        Some(state.progress_now())
    }

    /// Keeps the counts of a pass that is scanning or indexing, the first ones entering
    /// indexing, and returns what to tell the frontend; `None`, and no change, in any
    /// other stage.
    pub fn advance(&self, progress: &PassProgress) -> Option<Update> {
        let mut state = self.lock();
        let entered = match state.stage {
            Stage::Scanning => true,
            Stage::Indexing => false,
            Stage::Starting | Stage::Ready | Stage::Failed(_) => return None,
        };
        state.stage = Stage::Indexing;
        state.progress = *progress;
        Some(Update {
            progress: state.progress_now(),
            entered,
        })
    }

    /// Keeps what the index holds for its status.
    pub fn set_stored(&self, stored: StoredStatus) {
        self.lock().stored = stored;
    }

    /// Keeps whether this instance only reads the index.
    pub fn set_readonly(&self, readonly: bool) {
        self.lock().readonly = readonly;
    }

    /// Keeps why the last attempt to open the index failed.
    pub fn set_open_error(&self, kind: ErrorKind) {
        self.lock().open_error = Some(kind);
    }

    /// The status as the frontend sees it.
    pub fn status(&self) -> IndexStatus {
        let state = self.lock();
        IndexStatus::new(
            &state.progress_now(),
            state.stage.failure(),
            state.stored.clone(),
            state.readonly,
        )
    }

    /// Why there are no readers: the reason of the failed stage, so that the queries
    /// tell what the status tells; before that, the failure of the last attempt to
    /// open the index; otherwise that the index is not open yet.
    pub fn no_reader_kind(&self) -> ErrorKind {
        let state = self.lock();
        state
            .stage
            .failure()
            .or(state.open_error)
            .unwrap_or(ErrorKind::IndexUnavailable)
    }

    /// The state. A panic while the lock is held cannot leave it half changed, as each
    /// change assigns whole values computed before, so a poisoned lock is used as it is.
    fn lock(&self) -> MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Default for StatusCell {
    fn default() -> Self {
        Self::new()
    }
}

impl State {
    /// The phase and the counts.
    const fn progress_now(&self) -> IndexProgress {
        IndexProgress::new(self.stage.phase(), &self.progress)
    }
}
