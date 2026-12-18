//! The index of the application, opened and brought up to date in the background.
//!
//! [`IndexService::start`] opens the index on a thread of its own and runs one
//! indexing pass over the transcript roots there, while the callers read its status
//! and query the index through its readers. The service tells a [`ProgressSink`] how
//! far it has got, at most four times a second.

pub mod gate;
mod status;
mod throttle;

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};
use std::thread;
use std::time::{Duration, Instant};

use self::gate::{HomeDirs, PassGate, default_pass_gate};
use self::status::{Stage, StatusCell};
use self::throttle::Throttle;
use crate::dto::error::{AppError, ErrorKind};
use crate::dto::status::{IndexProgress, IndexStatus};
use crate::index::db::{DbError, IndexDb, IndexWriter};
use crate::index::pool::ReaderPool;
use crate::index::query::stored_status;
use crate::index::write::{Indexer, PassProgress};

#[cfg(test)]
mod tests;

/// Name of the indexer thread, as panic messages and thread lists show it.
const THREAD_NAME: &str = "aipdx-indexer";
/// Least time between two progress updates: at most four a second.
const PROGRESS_INTERVAL: Duration = Duration::from_millis(250);
/// How often an index that another instance writes is opened again while that instance
/// has not created or migrated its database yet.
const OPEN_RETRIES: u32 = 30;
/// Time between two attempts to open such an index.
const OPEN_RETRY_PAUSE: Duration = Duration::from_secs(1);

/// What the indexer thread is given.
pub struct Startup {
    /// The data directory of the index.
    pub data_dir: PathBuf,
    /// Where the transcript roots are; `None` opens the index without indexing.
    pub dirs: Option<HomeDirs>,
}

/// Why the indexing could not be started at all.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StartFailure {
    /// The data directory of the application could not be found: `index.unusable`.
    NoDataDir,
    /// The home directory of the user could not be found, so neither could the
    /// transcript folders: `index.setup_failed`.
    NoHomeDir,
}

/// Where the progress of the indexing goes, on the indexer thread.
pub trait ProgressSink: Send + Sync {
    /// Takes the phase and the counts of the indexing, as the status has them by then.
    fn send(&self, progress: IndexProgress);
}

/// The index, its status and the indexing that runs, shared by every caller.
///
/// The indexer thread alone writes the status, and holds the writer and the file gate
/// itself. One lock guards the status and is held only to read or assign it: never
/// while the indexer thread waits, writes or tells the sink. The readers are set once
/// and read without a lock.
pub struct IndexService {
    status: StatusCell,
    readers: OnceLock<ReaderPool>,
    cancel: AtomicBool,
    started: AtomicBool,
}

impl IndexService {
    /// A service whose index is not open: starting, without readers.
    pub fn new() -> Self {
        Self {
            status: StatusCell::new(),
            readers: OnceLock::new(),
            cancel: AtomicBool::new(false),
            started: AtomicBool::new(false),
        }
    }

    /// Opens the index and indexes the roots of `startup` on a new thread, and returns
    /// without waiting for either. Only the first call of [`Self::start`] or
    /// [`Self::fail_to_start`] counts; later ones do nothing.
    ///
    /// The thread opens the index in the data directory. While another instance holds
    /// the writer lock but has not created or migrated the database, it opens again
    /// every second, at most 30 times, before it fails. Once open, the readers serve
    /// the queries; a read-only index is ready then, and so is one started without
    /// [`Startup::dirs`], which keeps the writer lock as long as its readers live but
    /// writes nothing. Otherwise it resolves the roots, builds the file gate and runs
    /// one pass, then is ready, also when the pass was cancelled, or failed with the
    /// reason of the failure: `index.setup_failed` when the roots or the gate could not
    /// be set up, the kind of the database error, or `index.crashed` on a panic, whose
    /// message goes nowhere. A thread that cannot be started fails the status with
    /// `index.failed`.
    ///
    /// When the gate accepts no root and at least one candidate could not be taken,
    /// being refused by the deny list, not a usable path of a root, such as a relative
    /// one, or not reachable, no pass runs: the status fails with
    /// `index.setup_failed`, no source is stamped, and the readers still serve what
    /// earlier passes indexed. Missing candidates count for nothing, so a home without
    /// any transcript folder is ready with no roots. On Windows, where the gate has no
    /// file identities, every root found is out of reach, so every pass over a home
    /// with a transcript folder fails that way.
    pub fn start(self: &Arc<Self>, startup: Startup, sink: Arc<dyn ProgressSink>) {
        let thread = thread::Builder::new().name(THREAD_NAME.to_owned());
        self.start_on(thread, startup, sink, Arc::new(SystemClock));
    }

    /// Fails the status, in place of [`Self::start`], with the kind of `failure` (see
    /// [`StartFailure`]), which the queries get as well; the index is not opened. Does
    /// nothing once the service has started.
    pub fn fail_to_start(&self, failure: StartFailure) {
        if self.started.swap(true, Ordering::Relaxed) {
            return;
        }
        let kind = match failure {
            StartFailure::NoDataDir => ErrorKind::IndexUnusable,
            StartFailure::NoHomeDir => ErrorKind::IndexSetupFailed,
        };
        self.status.enter(Stage::Failed(kind));
    }

    /// Asks the indexing to stop and returns at once, waiting for nothing: the pass
    /// stops before its next transcript or after its next commit, and the attempts to
    /// open the index stop once the wait of a second in progress is over. A wait for
    /// the progress limit, of up to 250 ms, is not cut short either. A pass so stopped
    /// is ready, keeping what it committed.
    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::Relaxed);
    }

    /// The status of the index and of the indexing, without any input or output.
    pub fn status(&self) -> IndexStatus {
        self.status.status()
    }

    /// The readers of the index, for queries. The indexer thread takes one of them once
    /// the index is open, on entering indexing and at the end of the pass, so callers
    /// that hold every reader hold the indexing up until they let one go.
    ///
    /// # Errors
    /// While the index is not open: the reason of the failed status once the indexing
    /// has failed, the same kind as [`Self::status`] shows; before that, the kind of
    /// the last failed attempt to open it; otherwise `index.unavailable`.
    pub fn readers(&self) -> Result<ReaderPool, AppError> {
        self.readers
            .get()
            .cloned()
            .ok_or_else(|| AppError::new(self.status.no_reader_kind()))
    }

    /// Starts the indexer on `thread`.
    fn start_on(
        self: &Arc<Self>,
        thread: thread::Builder,
        startup: Startup,
        sink: Arc<dyn ProgressSink>,
        clock: Arc<dyn Clock>,
    ) {
        if self.started.swap(true, Ordering::Relaxed) {
            return;
        }
        let service = Arc::clone(self);
        let (thread_sink, thread_clock) = (Arc::clone(&sink), Arc::clone(&clock));
        // The handle is dropped: no one joins the thread or waits for it.
        let spawned = thread.spawn(move || service.run(startup, &*thread_sink, &*thread_clock));
        if spawned.is_err() {
            let mut out = Reporter::new(&*sink, &*clock);
            self.finish(&mut out, Stage::Failed(ErrorKind::IndexFailed));
        }
    }

    /// Opens the index and runs the pass; a panic on the way fails the indexing.
    fn run(&self, startup: Startup, sink: &dyn ProgressSink, clock: &dyn Clock) {
        let mut out = Reporter::new(sink, clock);
        if catch_unwind(AssertUnwindSafe(|| self.open_and_index(startup, &mut out))).is_ok() {
            return;
        }
        // The sink may panic again; the status changes before it is told.
        let crashed = || self.finish(&mut out, Stage::Failed(ErrorKind::IndexCrashed));
        drop(catch_unwind(AssertUnwindSafe(crashed)));
    }

    fn open_and_index(&self, startup: Startup, out: &mut Reporter<'_>) {
        let mut db = match self.open(&startup.data_dir, out.clock) {
            Ok(db) => db,
            Err(kind) => return self.finish(out, Stage::Failed(kind)),
        };
        let readers = self.readers.get_or_init(|| db.reader_pool());
        self.status.set_readonly(db.is_readonly());
        self.refresh(readers);
        let (Some(writer), Some(dirs)) = (db.take_writer(), startup.dirs) else {
            return self.finish(out, Stage::Ready);
        };
        if let Some(progress) = self.status.enter(Stage::Scanning) {
            out.must_send(progress);
        }
        let stage = match default_pass_gate(&dirs, db.data_dir()) {
            Ok(gate) if gate.refused_only() => Stage::Failed(ErrorKind::IndexSetupFailed),
            Ok(gate) => self.index(writer, gate, readers, out),
            Err(_) => Stage::Failed(ErrorKind::IndexSetupFailed),
        };
        self.refresh(readers);
        self.finish(out, stage);
    }

    /// Runs the pass and returns the stage it ends in.
    fn index(
        &self,
        mut writer: IndexWriter,
        gate: PassGate,
        readers: &ReaderPool,
        out: &mut Reporter<'_>,
    ) -> Stage {
        let mut indexer = Indexer::new(writer.connection(), &gate.gate);
        let mut on_progress = |progress: &PassProgress| self.advance(progress, readers, out);
        match indexer.run(gate.roots, &self.cancel, &mut on_progress) {
            Ok(_) => Stage::Ready,
            Err(error) => Stage::Failed(AppError::from(error).kind),
        }
    }

    /// Opens the index, again while another instance has not set up its database.
    fn open(&self, data_dir: &Path, clock: &dyn Clock) -> Result<IndexDb, ErrorKind> {
        let mut retries = 0;
        loop {
            let error = match IndexDb::open(data_dir) {
                Ok(db) => return Ok(db),
                Err(error) => error,
            };
            let kind = AppError::from(error).kind;
            let waiting = matches!(error, DbError::Missing | DbError::NotReady { .. });
            if !waiting || retries == OPEN_RETRIES || self.cancel.load(Ordering::Relaxed) {
                return Err(kind);
            }
            self.status.set_open_error(kind);
            retries += 1;
            clock.sleep(OPEN_RETRY_PAUSE);
        }
    }

    /// Keeps the counts of the pass and tells the sink: always when they enter
    /// indexing, after keeping the roots that the index holds by then, and otherwise
    /// when the limiter lets them through.
    fn advance(&self, progress: &PassProgress, readers: &ReaderPool, out: &mut Reporter<'_>) {
        let Some(update) = self.status.advance(progress) else {
            return;
        };
        if update.entered {
            self.refresh(readers);
            out.must_send(update.progress);
        } else {
            out.may_send(update.progress);
        }
    }

    /// Moves to the final `stage` and tells the sink, once its time is free.
    fn finish(&self, out: &mut Reporter<'_>, stage: Stage) {
        if let Some(progress) = self.status.enter(stage) {
            out.must_send(progress);
        }
    }

    /// Keeps the roots and the size that the index holds now; keeps the last ones
    /// when they cannot be read.
    fn refresh(&self, readers: &ReaderPool) {
        let stored = readers
            .get()
            .ok()
            .and_then(|reader| stored_status(reader.connection()).ok());
        if let Some(stored) = stored {
            self.status.set_stored(stored);
        }
    }
}

impl Default for IndexService {
    fn default() -> Self {
        Self::new()
    }
}

/// The time, as the indexer thread reads it and waits.
trait Clock: Send + Sync {
    /// Now.
    fn now(&self) -> Instant;
    /// Waits for `duration`.
    fn sleep(&self, duration: Duration);
}

/// The clock of the system.
struct SystemClock;

impl Clock for SystemClock {
    fn now(&self) -> Instant {
        Instant::now()
    }

    fn sleep(&self, duration: Duration) {
        thread::sleep(duration);
    }
}

/// Tells the sink at instants of the clock, each read just before the sink is told, at
/// least the interval apart: at most four updates in any second, as long as a wait
/// lasts at least as long as asked, as [`thread::sleep`] does.
struct Reporter<'a> {
    sink: &'a dyn ProgressSink,
    clock: &'a dyn Clock,
    throttle: Throttle,
}

impl<'a> Reporter<'a> {
    fn new(sink: &'a dyn ProgressSink, clock: &'a dyn Clock) -> Self {
        Self {
            sink,
            clock,
            throttle: Throttle::new(PROGRESS_INTERVAL),
        }
    }

    /// Tells the sink once the limiter has a free instant, waiting for it. After a wait
    /// the limiter counts from the time the clock reads then, so that a wait that
    /// lasted longer than asked brings the next update no closer.
    fn must_send(&mut self, progress: IndexProgress) {
        let wait = self.throttle.reserve(self.clock.now());
        if !wait.is_zero() {
            self.clock.sleep(wait);
            self.throttle.sent(self.clock.now());
        }
        self.sink.send(progress);
    }

    /// Tells the sink when the limiter lets it through now, and drops it otherwise.
    fn may_send(&mut self, progress: IndexProgress) {
        if self.throttle.admit(self.clock.now()) {
            self.sink.send(progress);
        }
    }
}
