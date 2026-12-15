//! Tests of the index service, with a clock that only moves when told. On every
//! platform: opening the index, read-only and while another instance sets it up,
//! starting once, and the status of a home whose transcript folder is refused, not a
//! directory or missing. On Unix: whole passes over synthetic transcripts in a
//! temporary home directory.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use tempfile::TempDir;

use super::gate::{HomeDirs, default_pass_gate};
use super::{Clock, IndexService, ProgressSink, Reporter, StartFailure, Startup};
use crate::dto::error::ErrorKind;
use crate::dto::status::{IndexPhase, IndexProgress};
use crate::index::db::IndexDb;
use crate::index::fsmode::{DATABASE_FILE, DataDir};
use crate::index::lock::{LockAttempt, WriterLock};
use crate::index::scan::RootState;
use crate::index::schema::{META_SCHEMA_VERSION_KEY, SCHEMA_VERSION};
use crate::index::write::PassProgress;

/// How often a read-only index is opened again, a second apart, as documented.
const RETRIES: usize = 30;
const SECOND: Duration = Duration::from_secs(1);
/// Longest a test waits for the indexer thread before it fails.
const PATIENCE: Duration = Duration::from_secs(30);
/// Longest a call that must not wait for the indexer thread may take before the test
/// fails.
const AT_ONCE: Duration = Duration::from_secs(3);
/// Most waits that a clock lets a test make: as many as the attempts to open again.
const MOST_SLEEPS: usize = RETRIES;
/// Least time between two updates: four a second, as documented.
const INTERVAL: Duration = Duration::from_millis(250);
/// Most updates that may go out in any second.
const MOST_PER_SECOND: usize = 4;

/// A clock that moves by `step` each time it is read and by the time of each wait,
/// and by `overrun` more after each wait, and runs a hook, if set, after each wait with
/// the number of waits so far. A wait past [`MOST_SLEEPS`] panics, so that waits
/// without end fail the test instead of holding it.
struct FakeClock {
    start: Instant,
    ticks: Mutex<Ticks>,
    on_sleep: Mutex<Option<SleepHook>>,
}

type SleepHook = Box<dyn FnMut(usize) + Send>;
type SendHook = Box<dyn FnMut(&IndexProgress) + Send>;

struct Ticks {
    elapsed: Duration,
    step: Duration,
    overrun: Duration,
    sleeps: Vec<Duration>,
}

impl FakeClock {
    fn new(step: Duration) -> Arc<Self> {
        Arc::new(Self {
            start: Instant::now(),
            ticks: Mutex::new(Ticks {
                elapsed: Duration::ZERO,
                step,
                overrun: Duration::ZERO,
                sleeps: Vec::new(),
            }),
            on_sleep: Mutex::new(None),
        })
    }

    fn on_sleep(&self, hook: impl FnMut(usize) + Send + 'static) {
        *lock(&self.on_sleep) = Some(Box::new(hook));
    }

    /// Makes each wait last `overrun` longer than asked, as a wait of the system may.
    fn overrun(&self, overrun: Duration) {
        lock(&self.ticks).overrun = overrun;
    }

    /// The time since the start, without moving the clock.
    fn elapsed(&self) -> Duration {
        lock(&self.ticks).elapsed
    }

    fn sleeps(&self) -> Vec<Duration> {
        lock(&self.ticks).sleeps.clone()
    }
}

impl Clock for FakeClock {
    fn now(&self) -> Instant {
        let mut ticks = lock(&self.ticks);
        let now = self.start + ticks.elapsed;
        let step = ticks.step;
        ticks.elapsed += step;
        now
    }

    fn sleep(&self, duration: Duration) {
        let count = {
            let mut ticks = lock(&self.ticks);
            ticks.sleeps.push(duration);
            let overrun = ticks.overrun;
            ticks.elapsed += duration + overrun;
            ticks.sleeps.len()
        };
        assert!(
            count <= MOST_SLEEPS,
            "wait {count}, more than any test makes"
        );
        if let Some(hook) = lock(&self.on_sleep).as_mut() {
            hook(count);
        }
    }
}

/// A sink that keeps what it is told with the time of the clock, runs a hook, if set,
/// on each update, and tells a channel, if set, when the indexing has ended.
struct Recorder {
    clock: Arc<FakeClock>,
    events: Mutex<Vec<(Duration, IndexProgress)>>,
    hook: Mutex<Option<SendHook>>,
    ended: Mutex<Option<Sender<()>>>,
}

impl Recorder {
    fn new(clock: &Arc<FakeClock>) -> Arc<Self> {
        Arc::new(Self {
            clock: Arc::clone(clock),
            events: Mutex::new(Vec::new()),
            hook: Mutex::new(None),
            ended: Mutex::new(None),
        })
    }

    fn ended(&self) -> Receiver<()> {
        let (sender, receiver) = mpsc::channel();
        *lock(&self.ended) = Some(sender);
        receiver
    }

    fn events(&self) -> Vec<(Duration, IndexProgress)> {
        lock(&self.events).clone()
    }

    fn phases(&self) -> Vec<IndexPhase> {
        self.events().iter().map(|(_, told)| told.phase).collect()
    }
}

impl ProgressSink for Recorder {
    fn send(&self, progress: IndexProgress) {
        lock(&self.events).push((self.clock.elapsed(), progress));
        if let Some(hook) = lock(&self.hook).as_mut() {
            hook(&progress);
        }
        if matches!(progress.phase, IndexPhase::Ready | IndexPhase::Failed)
            && let Some(ended) = lock(&self.ended).as_ref()
        {
            ended.send(()).ok();
        }
    }
}

/// How many of `times` lie in each second that starts at one of them, the most of them.
fn most_in_a_second(times: &[Duration]) -> usize {
    times
        .iter()
        .map(|&start| {
            let within = |at: &&Duration| **at >= start && **at - start < SECOND;
            times.iter().filter(within).count()
        })
        .max()
        .unwrap_or(0)
}

/// The lock, also after a hook panicked while holding it.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A new service, shared as the desktop shares it.
fn service() -> Arc<IndexService> {
    Arc::new(IndexService::new())
}

/// Runs the service on this thread.
fn run(service: &IndexService, startup: Startup, sink: &Recorder, clock: &FakeClock) {
    service.run(startup, sink, clock);
}

fn data_dir() -> TempDir {
    tempfile::tempdir().expect("data directory")
}

/// Home directories that name a home directory without roots.
fn no_roots(home: &Path) -> Option<HomeDirs> {
    Some(HomeDirs {
        home: home.to_path_buf(),
        claude_config_dir: None,
        anthropic_config_dir: None,
    })
}

/// Takes the writer lock of `dir` as another instance would, creating no index file.
fn hold_the_lock(dir: &Path) -> WriterLock {
    let dir = DataDir::prepare(dir).expect("the data directory").0;
    match WriterLock::try_acquire(&dir).expect("try the lock").0 {
        LockAttempt::Acquired(lock) => lock,
        LockAttempt::HeldElsewhere => panic!("the lock of a new directory is free"),
    }
}

/// How many rows `table` of the index has, read through the readers of `service`.
fn count(service: &IndexService, table: &str) -> i64 {
    let readers = service.readers().expect("readers");
    let reader = readers.get().expect("a reader");
    let sql = format!("SELECT count(*) FROM {table}");
    reader
        .connection()
        .query_row(&sql, [], |row| row.get(0))
        .expect("a count")
}

/// The kind of error that the queries get now.
fn query_error(service: &IndexService) -> Option<ErrorKind> {
    service.readers().err().map(|error| error.kind)
}

/// Asks `service` to stop, on another thread, and fails the test when the call has
/// not returned within [`AT_ONCE`]: a cancel never waits for the indexer thread.
fn cancel(service: &Arc<IndexService>) {
    let (done, returned) = mpsc::channel();
    let caller = Arc::clone(service);
    thread::spawn(move || {
        caller.cancel();
        done.send(()).ok();
    });
    returned
        .recv_timeout(AT_ONCE)
        .expect("a cancel that returns at once");
}

#[test]
fn the_service_may_be_shared_between_threads() {
    fn send_and_sync<T: Send + Sync>() {}
    send_and_sync::<IndexService>();
    send_and_sync::<Startup>();
}

#[test]
fn updates_stay_the_interval_apart_when_the_waits_last_longer_than_asked() {
    let clock = FakeClock::new(Duration::from_millis(1));
    clock.overrun(Duration::from_millis(20));
    let sink = Recorder::new(&clock);
    let update = IndexProgress::new(IndexPhase::Indexing, &PassProgress::default());
    let mut out = Reporter::new(&*sink, &*clock);
    for step in 0..3_000 {
        if step % 400 == 0 {
            out.must_send(update);
        } else {
            out.may_send(update);
        }
    }
    assert!(!clock.sleeps().is_empty());
    let times: Vec<Duration> = sink.events().iter().map(|(at, _)| *at).collect();
    let spaced = times.windows(2).all(|pair| pair[1] - pair[0] >= INTERVAL);
    assert!(spaced, "{times:?}");
    assert!(most_in_a_second(&times) <= MOST_PER_SECOND, "{times:?}");
}

#[test]
fn queries_before_the_index_is_open_get_unavailable() {
    let service = service();
    let status = service.status();
    assert_eq!(status.phase, IndexPhase::Starting);
    assert_eq!(status.failure, None);
    assert_eq!(query_error(&service), Some(ErrorKind::IndexUnavailable));
}

#[test]
fn an_index_given_no_roots_opens_ready_without_indexing() {
    let data = data_dir();
    let service = service();
    let clock = FakeClock::new(Duration::ZERO);
    let sink = Recorder::new(&clock);
    let startup = Startup {
        data_dir: data.path().to_path_buf(),
        dirs: None,
    };
    run(&service, startup, &sink, &clock);
    let status = service.status();
    assert_eq!((status.phase, status.failure), (IndexPhase::Ready, None));
    assert!(!status.readonly);
    assert!(status.db_bytes > 0);
    assert_eq!(sink.phases(), [IndexPhase::Ready]);
    assert_eq!(count(&service, "sources"), 0);
    assert!(clock.sleeps().is_empty());
    let second = IndexDb::open(data.path()).expect("a second handle");
    assert!(second.is_readonly());
}

#[test]
fn a_second_handle_opens_read_only_and_does_not_index() {
    let data = data_dir();
    let home = data_dir();
    let writer = IndexDb::open(data.path()).expect("the writing instance");
    let service = service();
    let clock = FakeClock::new(Duration::ZERO);
    let sink = Recorder::new(&clock);
    // A read-only index sets up no roots, so a refused one fails nothing.
    let startup = Startup {
        data_dir: data.path().to_path_buf(),
        dirs: no_roots(&home_with_a_refused_folder(home.path())),
    };
    run(&service, startup, &sink, &clock);
    let status = service.status();
    assert_eq!((status.phase, status.failure), (IndexPhase::Ready, None));
    assert!(status.readonly);
    assert_eq!((status.files_done, status.files_total), (0, 0));
    assert_eq!(sink.phases(), [IndexPhase::Ready]);
    assert_eq!(count(&service, "sources"), 0);
    drop(writer);
}

#[test]
fn a_read_only_index_is_opened_again_while_it_is_not_set_up_then_fails() {
    for (empty_file, kind) in [
        (false, ErrorKind::IndexMissing),
        (true, ErrorKind::IndexNotReady),
    ] {
        let data = data_dir();
        let _other = hold_the_lock(data.path());
        if empty_file {
            std::fs::write(data.path().join(DATABASE_FILE), "").expect("an empty database");
        }
        let service = service();
        let clock = FakeClock::new(Duration::ZERO);
        let sink = Recorder::new(&clock);
        let seen = Arc::new(Mutex::new(Vec::new()));
        let (watched, seen_there) = (Arc::clone(&service), Arc::clone(&seen));
        clock.on_sleep(move |_| {
            let status = watched.status();
            lock(&seen_there).push((status.phase, status.failure, query_error(&watched)));
        });
        let startup = Startup {
            data_dir: data.path().to_path_buf(),
            dirs: None,
        };
        run(&service, startup, &sink, &clock);
        assert_eq!(clock.sleeps(), vec![SECOND; RETRIES]);
        let waiting = (IndexPhase::Starting, None, Some(kind));
        assert_eq!(*lock(&seen), vec![waiting; RETRIES]);
        let status = service.status();
        assert_eq!(
            (status.phase, status.failure),
            (IndexPhase::Failed, Some(kind))
        );
        assert_eq!(query_error(&service), Some(kind));
        assert_eq!(sink.phases(), [IndexPhase::Failed]);
    }
}

#[test]
fn a_read_only_index_opens_once_the_other_instance_has_set_it_up() {
    let data = data_dir();
    let other = Arc::new(Mutex::new(Some(hold_the_lock(data.path()))));
    let writer: Arc<Mutex<Option<IndexDb>>> = Arc::new(Mutex::new(None));
    let service = service();
    let clock = FakeClock::new(Duration::ZERO);
    let sink = Recorder::new(&clock);
    let (dir, written) = (data.path().to_path_buf(), Arc::clone(&writer));
    clock.on_sleep(move |count| {
        if count == 2 {
            drop(lock(&other).take());
            let db = crate::testutil::retry_until_released(|| {
                IndexDb::open(&dir).ok().filter(|db| !db.is_readonly())
            });
            *lock(&written) = Some(db);
        }
    });
    let startup = Startup {
        data_dir: data.path().to_path_buf(),
        dirs: None,
    };
    run(&service, startup, &sink, &clock);
    assert_eq!(clock.sleeps(), [SECOND; 2]);
    let status = service.status();
    assert_eq!((status.phase, status.failure), (IndexPhase::Ready, None));
    assert!(status.readonly);
    assert_eq!(count(&service, "sources"), 0);
    assert!(lock(&writer).is_some());
}

#[test]
fn the_queries_get_the_kind_of_the_last_attempt_to_open_then_the_failure() {
    let newer = data_dir();
    let newer_file = newer_schema_database(newer.path());
    let data = data_dir();
    let _other = hold_the_lock(data.path());
    let service = service();
    let clock = FakeClock::new(Duration::ZERO);
    let sink = Recorder::new(&clock);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let (watched, seen_there) = (Arc::clone(&service), Arc::clone(&seen));
    let database = data.path().join(DATABASE_FILE);
    // The other instance creates its database, empty at first, then of a newer schema.
    clock.on_sleep(move |count| {
        lock(&seen_there).push(query_error(&watched));
        let created = match count {
            1 => std::fs::write(&database, ""),
            _ => std::fs::copy(&newer_file, &database).map(drop),
        };
        created.expect("the database of the other instance");
    });
    run(&service, startup_without_roots(data.path()), &sink, &clock);
    let waiting = [
        Some(ErrorKind::IndexMissing),
        Some(ErrorKind::IndexNotReady),
    ];
    assert_eq!(*lock(&seen), waiting);
    let status = service.status();
    let failed = (IndexPhase::Failed, Some(ErrorKind::IndexNewerSchema));
    assert_eq!((status.phase, status.failure), failed);
    assert_eq!(query_error(&service), failed.1);
}

#[test]
fn a_panic_between_the_attempts_to_open_fails_the_queries_alike() {
    let data = data_dir();
    let _other = hold_the_lock(data.path());
    let service = service();
    let clock = FakeClock::new(Duration::ZERO);
    let sink = Recorder::new(&clock);
    clock.on_sleep(|_| panic!("a panic while the index is opened again"));
    run(&service, startup_without_roots(data.path()), &sink, &clock);
    let status = service.status();
    let crashed = (IndexPhase::Failed, Some(ErrorKind::IndexCrashed));
    assert_eq!((status.phase, status.failure), crashed);
    assert_eq!(query_error(&service), crashed.1);
    assert_eq!(sink.phases(), [IndexPhase::Failed]);
}

/// Makes in `dir` an index of a schema newer than this version knows, and returns its
/// database file.
fn newer_schema_database(dir: &Path) -> PathBuf {
    drop(IndexDb::open(dir).expect("an index"));
    let file = dir.join(DATABASE_FILE);
    let conn = rusqlite::Connection::open(&file).expect("a connection");
    let newer = (SCHEMA_VERSION + 1).to_string();
    conn.execute(
        "UPDATE meta SET value = ?1 WHERE key = ?2",
        (newer, META_SCHEMA_VERSION_KEY),
    )
    .expect("a newer schema");
    file
}

#[test]
fn a_cancel_stops_the_attempts_to_open() {
    let data = data_dir();
    let _other = hold_the_lock(data.path());
    let service = service();
    let clock = FakeClock::new(Duration::ZERO);
    let sink = Recorder::new(&clock);
    let cancelled = Arc::clone(&service);
    clock.on_sleep(move |_| cancel(&cancelled));
    let startup = Startup {
        data_dir: data.path().to_path_buf(),
        dirs: None,
    };
    run(&service, startup, &sink, &clock);
    assert_eq!(clock.sleeps(), [SECOND]);
    assert_eq!(service.status().failure, Some(ErrorKind::IndexMissing));
}

#[test]
fn a_service_that_cannot_find_its_directories_fails_with_the_kind_of_each() {
    for (failure, kind) in [
        (StartFailure::NoDataDir, ErrorKind::IndexUnusable),
        (StartFailure::NoHomeDir, ErrorKind::IndexSetupFailed),
    ] {
        let service = service();
        service.fail_to_start(failure);
        let status = service.status();
        assert_eq!(
            (status.phase, status.failure),
            (IndexPhase::Failed, Some(kind))
        );
        assert_eq!(query_error(&service), Some(kind));
    }
}

#[test]
fn a_home_whose_only_transcript_folder_is_refused_fails_setup_without_a_pass() {
    let (home, data) = (data_dir(), data_dir());
    let dirs = no_roots(&home_with_a_refused_folder(home.path()));
    let gate = default_pass_gate(dirs.as_ref().expect("home directories"), data.path());
    let gate = gate.expect("the gate of the roots");
    let reported = gate.not_accepted.iter().map(|report| &report.state);
    let refused = reported.filter(|state| !matches!(state, RootState::Missing));
    assert_eq!((gate.roots.len(), refused.count()), (0, 1));
    let (service, sink) = run_over_dirs(data.path(), dirs);
    assert_setup_failed_without_a_pass(&service, &sink);
    let told: Vec<IndexProgress> = sink.events().iter().map(|(_, told)| *told).collect();
    let none = PassProgress::default();
    let expected = [
        IndexProgress::new(IndexPhase::Scanning, &none),
        IndexProgress::new(IndexPhase::Failed, &none),
    ];
    assert_eq!(told, expected);
    let status = service.status();
    assert!(status.roots.is_empty());
    assert_eq!((status.files_total, status.bytes_total), (0, 0));
    assert_eq!(count(&service, "sources"), 0);
}

#[test]
fn a_home_whose_only_transcript_folder_is_a_file_fails_setup_without_a_pass() {
    const FILE: &str = "Invalid(Io(NotADirectory))";
    // The default folder first, then the folder of older versions after a missing one.
    for (folder, states) in [
        (&[".claude"][..], [FILE, "Missing"]),
        (&[".config", "claude"][..], ["Missing", FILE]),
    ] {
        let (home, data) = (data_dir(), data_dir());
        let file = folder
            .iter()
            .fold(home.path().to_path_buf(), |path, name| path.join(name));
        std::fs::create_dir_all(file.parent().expect("a parent")).expect("a directory");
        std::fs::write(&file, "").expect("a file");
        let dirs = no_roots(home.path());
        assert_gate(dirs.as_ref(), data.path(), 0, &states);
        let (service, sink) = run_over_dirs(data.path(), dirs);
        assert_setup_failed_without_a_pass(&service, &sink);
        assert_eq!(count(&service, "sources"), 0);
    }
}

#[test]
fn a_configuration_directory_that_is_no_path_of_a_root_fails_setup_without_a_pass() {
    let home = data_dir();
    let up_and_back = home.path().join("x").join("..").join("claude");
    for config_dir in [OsString::from("relative/dir"), up_and_back.into_os_string()] {
        let data = data_dir();
        let dirs = with_config_dir(home.path(), config_dir);
        let states = ["Missing", "Invalid(InvalidPath)", "Missing"];
        assert_gate(dirs.as_ref(), data.path(), 0, &states);
        let (service, sink) = run_over_dirs(data.path(), dirs);
        assert_setup_failed_without_a_pass(&service, &sink);
        assert_eq!(count(&service, "sources"), 0);
    }
}

/// Home directories that name `home` and the configuration directory `config_dir`.
fn with_config_dir(home: &Path, config_dir: OsString) -> Option<HomeDirs> {
    Some(HomeDirs {
        claude_config_dir: Some(config_dir),
        ..no_roots(home)?
    })
}

#[test]
fn a_home_without_any_transcript_folder_ends_ready_without_roots() {
    let (home, data) = (data_dir(), data_dir());
    let dirs = no_roots(home.path());
    assert_gate(dirs.as_ref(), data.path(), 0, &["Missing", "Missing"]);
    let (service, sink) = run_over_dirs(data.path(), dirs);
    let phases = [
        IndexPhase::Scanning,
        IndexPhase::Indexing,
        IndexPhase::Ready,
    ];
    assert_eq!(sink.phases(), phases);
    let status = service.status();
    assert_eq!((status.phase, status.failure), (IndexPhase::Ready, None));
    assert_eq!((status.files_total, status.bytes_total), (0, 0));
    assert!(status.roots.is_empty());
    assert_eq!(count(&service, "sources"), 0);
}

/// Checks what the gate of a pass over `dirs` makes of their candidates: it accepts
/// `roots` of them, and the others end in `states`, as their debug form shows them.
fn assert_gate(dirs: Option<&HomeDirs>, data: &Path, roots: usize, states: &[&str]) {
    let (accepted, reported) = gate_report(dirs, data);
    assert_eq!(accepted, roots);
    assert_eq!(reported, states);
}

/// How many roots the gate of a pass over `dirs` accepts, and the state of each other
/// candidate as its debug form shows it.
fn gate_report(dirs: Option<&HomeDirs>, data: &Path) -> (usize, Vec<String>) {
    let gate = default_pass_gate(dirs.expect("home directories"), data);
    let gate = gate.expect("the gate of the roots");
    let reported = gate.not_accepted.iter();
    let reported = reported.map(|report| format!("{:?}", report.state));
    (gate.roots.len(), reported.collect())
}

/// Runs a new service over `dirs` with the index in `data`.
fn run_over_dirs(data: &Path, dirs: Option<HomeDirs>) -> (Arc<IndexService>, Arc<Recorder>) {
    let service = service();
    let clock = FakeClock::new(Duration::ZERO);
    let sink = Recorder::new(&clock);
    let startup = Startup {
        data_dir: data.to_path_buf(),
        dirs,
    };
    run(&service, startup, &sink, &clock);
    (service, sink)
}

/// The indexing failed setting up its roots, ran no pass and left the readers open.
fn assert_setup_failed_without_a_pass(service: &IndexService, sink: &Recorder) {
    let status = service.status();
    let failed = (IndexPhase::Failed, Some(ErrorKind::IndexSetupFailed));
    assert_eq!((status.phase, status.failure), failed);
    assert_eq!(sink.phases(), [IndexPhase::Scanning, IndexPhase::Failed]);
    assert_eq!(query_error(service), None);
}

/// Makes `dir` a home whose default transcript folder holds a transcript and is a
/// link into a secret directory, which the gate refuses.
#[cfg(unix)]
fn home_with_a_refused_folder(dir: &Path) -> PathBuf {
    let home = dir.canonicalize().expect("a canonical home");
    let refused = home.join(".ssh").join("claude");
    write_a_transcript(&refused);
    std::os::unix::fs::symlink(&refused, home.join(".claude")).expect("a link");
    home
}

/// Makes `dir` a home whose default transcript folder holds a transcript. Without file
/// identities the gate takes it for not reachable.
#[cfg(not(unix))]
fn home_with_a_refused_folder(dir: &Path) -> PathBuf {
    write_a_transcript(&dir.join(".claude"));
    dir.to_path_buf()
}

/// Writes a transcript of one line into `root`.
fn write_a_transcript(root: &Path) {
    let project = root.join("projects").join("-w");
    std::fs::create_dir_all(&project).expect("a project directory");
    let transcript = project.join("00000000-0000-4000-8000-000000000001.jsonl");
    std::fs::write(transcript, "{\"type\": \"user\"}\n").expect("a transcript");
}

#[test]
fn the_service_starts_once_and_its_thread_is_not_waited_for() {
    let data = data_dir();
    let _other = hold_the_lock(data.path());
    let service = service();
    let clock = FakeClock::new(Duration::ZERO);
    let sink = Recorder::new(&clock);
    let ended = sink.ended();
    let (go, gone_on) = mpsc::channel::<()>();
    let waiting = pause_on_first_sleep(&clock, gone_on);
    service.start_on(
        indexer_thread(),
        startup_without_roots(data.path()),
        Arc::clone(&sink) as Arc<dyn ProgressSink>,
        Arc::clone(&clock) as Arc<dyn Clock>,
    );
    waiting
        .recv_timeout(PATIENCE)
        .expect("the thread waits to open again");
    // The indexer thread is waiting: none of these calls may wait for it.
    let other_data = data_dir();
    let other_sink = Recorder::new(&clock);
    service.start_on(
        indexer_thread(),
        startup_without_roots(other_data.path()),
        Arc::clone(&other_sink) as Arc<dyn ProgressSink>,
        Arc::clone(&clock) as Arc<dyn Clock>,
    );
    service.fail_to_start(StartFailure::NoDataDir);
    cancel(&service);
    assert_eq!(service.status().phase, IndexPhase::Starting);
    assert_eq!(query_error(&service), Some(ErrorKind::IndexMissing));
    go.send(()).expect("the thread waits");
    ended.recv_timeout(PATIENCE).expect("the indexing ends");
    assert_eq!(sink.phases(), [IndexPhase::Failed]);
    assert_eq!(service.status().failure, Some(ErrorKind::IndexMissing));
    assert!(other_sink.events().is_empty());
    assert!(!other_data.path().join(DATABASE_FILE).exists());
}

#[test]
fn a_start_after_fail_to_start_starts_no_thread_and_keeps_the_failure() {
    let data = data_dir();
    // A thread, were one started, would wait to open the index again and hold the
    // service until the test ends.
    let _other = hold_the_lock(data.path());
    let service = service();
    service.fail_to_start(StartFailure::NoHomeDir);
    let clock = FakeClock::new(Duration::ZERO);
    let sink = Recorder::new(&clock);
    let (_go, gone_on) = mpsc::channel::<()>();
    let _waiting = pause_on_first_sleep(&clock, gone_on);
    service.start_on(
        indexer_thread(),
        startup_without_roots(data.path()),
        Arc::clone(&sink) as Arc<dyn ProgressSink>,
        Arc::clone(&clock) as Arc<dyn Clock>,
    );
    assert_eq!(Arc::strong_count(&service), 1, "a thread holds the service");
    let status = service.status();
    let failed = (IndexPhase::Failed, Some(ErrorKind::IndexSetupFailed));
    assert_eq!((status.phase, status.failure), failed);
    assert_eq!(query_error(&service), Some(ErrorKind::IndexSetupFailed));
    assert!(sink.events().is_empty());
    assert!(clock.sleeps().is_empty());
    assert!(!data.path().join(DATABASE_FILE).exists());
}

#[test]
fn a_fail_to_start_after_a_start_keeps_the_indexing() {
    let data = data_dir();
    let _other = hold_the_lock(data.path());
    let service = service();
    let clock = FakeClock::new(Duration::ZERO);
    let sink = Recorder::new(&clock);
    let ended = sink.ended();
    let (go, gone_on) = mpsc::channel::<()>();
    let waiting = pause_on_first_sleep(&clock, gone_on);
    service.start_on(
        indexer_thread(),
        startup_without_roots(data.path()),
        Arc::clone(&sink) as Arc<dyn ProgressSink>,
        Arc::clone(&clock) as Arc<dyn Clock>,
    );
    waiting.recv_timeout(PATIENCE).expect("the thread waits");
    service.fail_to_start(StartFailure::NoHomeDir);
    assert_eq!(service.status().phase, IndexPhase::Starting);
    assert_eq!(query_error(&service), Some(ErrorKind::IndexMissing));
    cancel(&service);
    go.send(()).expect("the thread waits");
    ended.recv_timeout(PATIENCE).expect("the indexing ends");
    assert_eq!(sink.phases(), [IndexPhase::Failed]);
    assert_eq!(service.status().failure, Some(ErrorKind::IndexMissing));
}

/// Makes the first wait of `clock` tell the returned channel and then wait for
/// `gone_on`.
fn pause_on_first_sleep(clock: &FakeClock, gone_on: Receiver<()>) -> Receiver<()> {
    let (waiting, wait) = mpsc::channel();
    let gone_on = Mutex::new(gone_on);
    clock.on_sleep(move |count| {
        if count == 1 {
            waiting.send(()).expect("the test waits");
            lock(&gone_on).recv().expect("the test lets it go on");
        }
    });
    wait
}

fn indexer_thread() -> thread::Builder {
    thread::Builder::new().name("test-indexer".to_owned())
}

fn startup_without_roots(dir: &Path) -> Startup {
    Startup {
        data_dir: dir.to_path_buf(),
        dirs: None,
    }
}

/// A thread whose stack cannot be had, so that it cannot be started.
#[cfg(all(target_os = "linux", target_pointer_width = "64"))]
fn unstartable_thread() -> thread::Builder {
    thread::Builder::new().stack_size(1 << 62)
}

#[cfg(all(target_os = "linux", target_pointer_width = "64"))]
#[test]
fn a_thread_that_cannot_be_started_fails_the_status() {
    let data = data_dir();
    let service = service();
    let clock = FakeClock::new(Duration::ZERO);
    let sink = Recorder::new(&clock);
    service.start_on(
        unstartable_thread(),
        startup_without_roots(data.path()),
        Arc::clone(&sink) as Arc<dyn ProgressSink>,
        Arc::clone(&clock) as Arc<dyn Clock>,
    );
    let status = service.status();
    let failed = (IndexPhase::Failed, Some(ErrorKind::IndexFailed));
    assert_eq!((status.phase, status.failure), failed);
    assert_eq!(query_error(&service), Some(ErrorKind::IndexFailed));
    assert_eq!(sink.phases(), [IndexPhase::Failed]);
    assert!(!data.path().join(DATABASE_FILE).exists());
}

#[cfg(all(target_os = "linux", target_pointer_width = "64"))]
#[test]
fn a_second_start_starts_no_thread() {
    let data = data_dir();
    let _other = hold_the_lock(data.path());
    let service = service();
    let clock = FakeClock::new(Duration::ZERO);
    let sink = Recorder::new(&clock);
    let ended = sink.ended();
    let (go, gone_on) = mpsc::channel::<()>();
    let waiting = pause_on_first_sleep(&clock, gone_on);
    service.start_on(
        indexer_thread(),
        startup_without_roots(data.path()),
        Arc::clone(&sink) as Arc<dyn ProgressSink>,
        Arc::clone(&clock) as Arc<dyn Clock>,
    );
    waiting.recv_timeout(PATIENCE).expect("the thread waits");
    // A second thread would fail to start and fail the status at once.
    service.start_on(
        unstartable_thread(),
        startup_without_roots(data.path()),
        Arc::clone(&sink) as Arc<dyn ProgressSink>,
        Arc::clone(&clock) as Arc<dyn Clock>,
    );
    assert_eq!(service.status().phase, IndexPhase::Starting);
    cancel(&service);
    go.send(()).expect("the thread waits");
    ended.recv_timeout(PATIENCE).expect("the indexing ends");
    assert_eq!(sink.phases(), [IndexPhase::Failed]);
    assert_eq!(service.status().failure, Some(ErrorKind::IndexMissing));
}

/// Whole passes through the real file gate, on Unix where it can open files.
#[cfg(unix)]
mod on_disk {
    use std::collections::HashSet;
    use std::sync::atomic::{AtomicBool, Ordering};

    use std::path::{Path, PathBuf};
    use std::sync::mpsc;
    use std::sync::{Arc, Mutex};
    use std::thread;
    use std::time::Duration;

    use rusqlite::Connection;
    use serde_json::json;
    use tempfile::TempDir;

    use super::{
        AT_ONCE, Clock, FakeClock, INTERVAL, IndexService, MOST_PER_SECOND, PATIENCE, ProgressSink,
        Recorder, SendHook, Startup, assert_gate, assert_setup_failed_without_a_pass, cancel,
        count, data_dir, gate_report, indexer_thread, lock, most_in_a_second, no_roots, run,
        run_over_dirs, service, with_config_dir, write_a_transcript,
    };
    use crate::dto::error::ErrorKind;
    use crate::dto::status::{IndexPhase, IndexProgress};
    use crate::index::fsmode::DATABASE_FILE;
    use crate::index::query::stored_status;
    use crate::index::scan::tests::PassHome;
    use crate::index::write::PassProgress;

    /// A text that no update and no status may show.
    const CANARY: &str = "canary-3f9a-transcript";
    /// Transcripts that [`Home::new`] adds to the two of [`PassHome`].
    const ADDED: u64 = 2;
    const FILES: u64 = 2 + ADDED;
    /// The transcripts read to their end.
    const FILES_OK: &str = "files WHERE status = 'ok'";
    /// The sources whose scan has not been stamped.
    const UNSTAMPED: &str = "sources WHERE last_scan_at IS NULL";
    /// A clock step longer than the interval of the limiter: every update goes out.
    const SLOW: Duration = Duration::from_millis(300);
    /// Refuses every later write of a transcript.
    const REFUSE_WRITES_SQL: &str = "CREATE TRIGGER refuse_writes BEFORE UPDATE ON files \
                                     BEGIN SELECT RAISE(ABORT, 'refused'); END";

    /// A home directory with two roots that hold four transcripts, and a data
    /// directory.
    struct Home {
        home: PassHome,
        data: TempDir,
    }

    impl Home {
        fn new() -> Self {
            let home = Self {
                home: PassHome::new(),
                data: data_dir(),
            };
            for n in 0..ADDED {
                home.add(&format!("-work-{n}"), n, &format!("/work/{n}"), "hello");
            }
            home
        }

        /// Adds a transcript whose one user line was written in `cwd` and says `text`.
        fn add(&self, project: &str, n: u64, cwd: &str, text: &str) {
            let line = json!({"type": "user", "cwd": cwd, "timestamp": "2026-01-02T03:04:05Z",
                              "message": {"content": text}});
            let path = self
                .home
                .default_root()
                .join("projects")
                .join(project)
                .join(format!("00000000-0000-4000-8000-{n:012}.jsonl"));
            self.home.write(&path, format!("{line}\n").as_bytes());
        }

        fn home_dir(&self) -> PathBuf {
            let root = self.home.default_root();
            root.parent().expect("the home directory").to_path_buf()
        }

        fn startup(&self) -> Startup {
            Startup {
                data_dir: self.data.path().to_path_buf(),
                dirs: no_roots(&self.home_dir()),
            }
        }

        fn database(&self) -> PathBuf {
            self.data.path().join(DATABASE_FILE)
        }
    }

    impl Recorder {
        fn on_send(&self, hook: impl FnMut(&IndexProgress) + Send + 'static) {
            let hook: SendHook = Box::new(hook);
            *lock(&self.hook) = Some(hook);
        }

        fn last(&self) -> IndexProgress {
            self.events().last().expect("an update").1
        }
    }

    /// Runs the service over `home` with a clock that moves by `step` on each read.
    fn run_over(home: &Home, step: Duration) -> (Arc<IndexService>, Arc<Recorder>, Arc<FakeClock>) {
        let service = service();
        let clock = FakeClock::new(step);
        let sink = Recorder::new(&clock);
        run(&service, home.startup(), &sink, &clock);
        (service, sink, clock)
    }

    /// The rank of a phase: the phases of one pass never go down.
    fn rank(phase: IndexPhase) -> u8 {
        match phase {
            IndexPhase::Starting => 0,
            IndexPhase::Scanning => 1,
            IndexPhase::Indexing => 2,
            IndexPhase::Ready | IndexPhase::Failed => 3,
        }
    }

    /// The phase and the counts of the status, as an update carries them.
    fn told(service: &IndexService) -> IndexProgress {
        let status = service.status();
        IndexProgress {
            phase: status.phase,
            files_done: status.files_done,
            files_total: status.files_total,
            bytes_done: status.bytes_done,
            bytes_total: status.bytes_total,
            bad_lines: status.bad_lines,
        }
    }

    #[test]
    fn a_first_launch_indexes_every_root_and_ends_ready() {
        let home = Home::new();
        let service = service();
        let clock = FakeClock::new(Duration::from_millis(100));
        let sink = Recorder::new(&clock);
        /// The status read, if it answered, and the update told meanwhile.
        type Behind = Vec<(Option<IndexProgress>, IndexProgress)>;
        let behind: Arc<Mutex<Behind>> = Arc::default();
        let (watched, seen) = (Arc::clone(&service), Arc::clone(&behind));
        // The status is read on another thread: when the sink is told with the status
        // lock held, the read waits and the test fails instead of holding, without
        // waiting again once a read has not answered.
        sink.on_send(move |progress| {
            if lock(&seen).iter().any(|(now, _)| now.is_none()) {
                return;
            }
            let (answer, answered) = mpsc::channel();
            let reader = Arc::clone(&watched);
            thread::spawn(move || answer.send(told(&reader)).ok());
            let now = answered.recv_timeout(AT_ONCE).ok();
            if now != Some(*progress) {
                lock(&seen).push((now, *progress));
            }
        });
        run(&service, home.startup(), &sink, &clock);
        assert!(lock(&behind).is_empty(), "{:?}", lock(&behind));
        let status = service.status();
        assert_eq!((status.phase, status.failure), (IndexPhase::Ready, None));
        assert_eq!((status.files_done, status.files_total), (FILES, FILES));
        assert_eq!(status.bytes_done, status.bytes_total);
        assert_eq!(status.roots.len(), 2);
        let readers = service.readers().expect("readers");
        let stored = stored_status(readers.get().expect("a reader").connection()).expect("stored");
        assert_eq!(
            (status.roots, status.db_bytes),
            (stored.roots, stored.db_bytes)
        );
        assert!(!status.readonly);
        assert_eq!(sink.last(), told(&service));
        let events = sink.events();
        assert_eq!(events[0].1.phase, IndexPhase::Scanning);
        assert!(
            events
                .windows(2)
                .all(|pair| rank(pair[0].1.phase) <= rank(pair[1].1.phase))
        );
        assert!(events.len() > 3, "{events:?}");
        let gaps_ok = events
            .windows(2)
            .all(|pair| pair[1].0 - pair[0].0 >= INTERVAL);
        assert!(gaps_ok, "{events:?}");
        let times: Vec<Duration> = events.iter().map(|(at, _)| *at).collect();
        assert!(most_in_a_second(&times) <= MOST_PER_SECOND, "{events:?}");
        assert_eq!(
            count(&service, FILES_OK),
            i64::try_from(FILES).expect("small")
        );
        assert_eq!(count(&service, UNSTAMPED), 0);
    }

    #[test]
    fn every_phase_and_the_first_and_last_counts_go_out_however_fast() {
        let home = Home::new();
        let (service, sink, clock) = run_over(&home, Duration::ZERO);
        let status = service.status();
        let first = PassProgress {
            files_total: FILES,
            bytes_total: status.bytes_total,
            ..PassProgress::default()
        };
        let last = PassProgress {
            files_done: FILES,
            bytes_done: status.bytes_total,
            ..first
        };
        let told: Vec<IndexProgress> = sink.events().iter().map(|(_, told)| *told).collect();
        assert_eq!(
            told,
            [
                IndexProgress::new(IndexPhase::Scanning, &PassProgress::default()),
                IndexProgress::new(IndexPhase::Indexing, &first),
                IndexProgress::new(IndexPhase::Ready, &last),
            ]
        );
        assert_eq!(clock.sleeps(), [INTERVAL; 2]);
        let times: Vec<Duration> = sink.events().iter().map(|(at, _)| *at).collect();
        assert_eq!(times, [Duration::ZERO, INTERVAL, INTERVAL * 2]);
    }

    #[test]
    fn a_gate_that_cannot_be_built_fails_and_the_readers_still_work() {
        let home = Home::new();
        let service = service();
        let clock = FakeClock::new(Duration::ZERO);
        let sink = Recorder::new(&clock);
        let startup = Startup {
            dirs: no_roots(Path::new("relative-home")),
            ..home.startup()
        };
        run(&service, startup, &sink, &clock);
        let status = service.status();
        let failed = (IndexPhase::Failed, Some(ErrorKind::IndexSetupFailed));
        assert_eq!((status.phase, status.failure), failed);
        assert_eq!(sink.phases(), [IndexPhase::Scanning, IndexPhase::Failed]);
        assert_eq!(count(&service, "sources"), 0);
    }

    #[test]
    fn a_database_error_fails_the_indexing_and_keeps_what_it_committed() {
        let home = Home::new();
        let service = service();
        let clock = FakeClock::new(SLOW);
        let sink = Recorder::new(&clock);
        let database = home.database();
        let refused = AtomicBool::new(false);
        sink.on_send(move |progress| {
            if progress.files_done == 1 && !refused.swap(true, Ordering::Relaxed) {
                let conn = Connection::open(&database).expect("another connection");
                conn.execute_batch(REFUSE_WRITES_SQL).expect("a trigger");
            }
        });
        run(&service, home.startup(), &sink, &clock);
        let status = service.status();
        let failed = (IndexPhase::Failed, Some(ErrorKind::IndexFailed));
        assert_eq!((status.phase, status.failure), failed);
        assert_eq!(status.files_done, 1);
        assert_eq!(sink.last().phase, IndexPhase::Failed);
        assert_eq!(count(&service, FILES_OK), 1);
        assert_eq!(count(&service, UNSTAMPED), 2);
    }

    #[test]
    fn a_panic_on_the_indexer_thread_fails_the_indexing_and_keeps_the_service() {
        let home = Home::new();
        let service = service();
        let clock = FakeClock::new(SLOW);
        let sink = Recorder::new(&clock);
        let panicked = AtomicBool::new(false);
        sink.on_send(move |progress| {
            if progress.files_done == 1 && !panicked.swap(true, Ordering::Relaxed) {
                panic!("{CANARY}");
            }
        });
        run(&service, home.startup(), &sink, &clock);
        let status = service.status();
        let crashed = (IndexPhase::Failed, Some(ErrorKind::IndexCrashed));
        assert_eq!((status.phase, status.failure), crashed);
        assert_eq!(status.files_done, 1);
        assert_eq!(sink.last().phase, IndexPhase::Failed);
        assert_eq!(count(&service, FILES_OK), 1);
        assert_eq!(count(&service, UNSTAMPED), 2);
        let printed = format!("{status:?} {:?}", sink.events());
        assert!(!printed.contains(CANARY));
    }

    #[test]
    fn a_sink_that_panics_again_after_a_panic_leaves_the_status_failed() {
        let home = Home::new();
        let service = service();
        let clock = FakeClock::new(Duration::ZERO);
        let sink = Recorder::new(&clock);
        sink.on_send(|progress| {
            if progress.phase != IndexPhase::Scanning {
                panic!("{CANARY}");
            }
        });
        run(&service, home.startup(), &sink, &clock);
        let status = service.status();
        let crashed = (IndexPhase::Failed, Some(ErrorKind::IndexCrashed));
        assert_eq!((status.phase, status.failure), crashed);
        assert_eq!(count(&service, UNSTAMPED), 2);
    }

    #[test]
    fn a_cancel_before_the_pass_ends_ready_without_stamping() {
        let home = Home::new();
        let service = service();
        let clock = FakeClock::new(Duration::ZERO);
        let sink = Recorder::new(&clock);
        cancel(&service);
        run(&service, home.startup(), &sink, &clock);
        let status = service.status();
        assert_eq!((status.phase, status.failure), (IndexPhase::Ready, None));
        assert_eq!(sink.phases(), [IndexPhase::Scanning, IndexPhase::Ready]);
        assert_eq!(status.roots.len(), 2);
        assert_eq!(count(&service, UNSTAMPED), 2);
        assert_eq!(count(&service, FILES_OK), 0);
    }

    #[test]
    fn a_cancel_returns_at_once_and_queries_answer_while_a_pass_runs() {
        let home = Home::new();
        let service = service();
        let clock = FakeClock::new(Duration::ZERO);
        let sink = Recorder::new(&clock);
        let ended = sink.ended();
        let (reached, at_indexing) = mpsc::channel();
        let (go, gone_on) = mpsc::channel::<()>();
        let gone_on = Mutex::new(gone_on);
        sink.on_send(move |progress| {
            if progress.phase == IndexPhase::Indexing {
                reached.send(()).expect("the test waits");
                lock(&gone_on).recv().expect("the test lets it go on");
            }
        });
        service.start_on(
            indexer_thread(),
            home.startup(),
            Arc::clone(&sink) as Arc<dyn ProgressSink>,
            Arc::clone(&clock) as Arc<dyn Clock>,
        );
        at_indexing
            .recv_timeout(PATIENCE)
            .expect("the pass reaches indexing");
        let (answer, answered) = mpsc::channel();
        let caller = Arc::clone(&service);
        thread::spawn(move || {
            caller.cancel();
            let status = caller.status();
            let sources = count(&caller, "sources");
            answer
                .send((status.phase, status.roots.len(), sources))
                .ok();
        });
        let answer = answered
            .recv_timeout(AT_ONCE)
            .expect("an answer while the indexer waits");
        assert_eq!(answer, (IndexPhase::Indexing, 2, 2));
        go.send(()).expect("the indexer waits");
        ended.recv_timeout(PATIENCE).expect("the indexing ends");
        let status = service.status();
        assert_eq!((status.phase, status.failure), (IndexPhase::Ready, None));
        assert_eq!(count(&service, FILES_OK), 0);
        assert_eq!(count(&service, UNSTAMPED), 2);
    }

    #[test]
    fn no_update_or_status_carries_transcript_text() {
        let home = Home::new();
        home.add(&format!("-{CANARY}"), 9, &format!("/{CANARY}"), CANARY);
        let (service, sink, _clock) = run_over(&home, Duration::from_millis(100));
        let status = service.status();
        assert_eq!(status.phase, IndexPhase::Ready);
        let mut printed = vec![
            format!("{status:?}"),
            serde_json::to_string(&status).expect("json"),
        ];
        for (_, progress) in sink.events() {
            printed.extend([
                format!("{progress:?}"),
                serde_json::to_string(&progress).expect("json"),
            ]);
        }
        for text in &printed {
            assert!(!text.contains(CANARY), "{text}");
        }
        let roots: HashSet<String> = status
            .roots
            .iter()
            .map(|root| serde_json::to_string(&root.display_path).expect("json"))
            .collect();
        let expected: HashSet<String> = [home.home.default_root(), home.home.legacy_root()]
            .iter()
            .map(|root| serde_json::to_string(root).expect("json"))
            .collect();
        assert_eq!(roots, expected);
    }

    /// Permissions that grant nobody access, and ones that give the owner all of it back.
    const NO_ACCESS: u32 = 0o000;
    const OWNER_ONLY: u32 = 0o700;
    /// The transcripts of the index, with the state of each.
    const FILE_STATES: &str = "SELECT id || ' ' || status FROM files ORDER BY id";
    /// The sources of the index, with when each was added and last scanned.
    const SOURCE_STAMPS: &str = "SELECT id || ' ' || root_path || ' ' || enabled || ' ' || \
                                 added_at || ' ' || ifnull(last_scan_at, 'none') \
                                 FROM sources ORDER BY id";
    /// The sessions whose source has gone.
    const GONE_SESSIONS: &str = "sessions WHERE source_gone != 0";

    /// A temporary home directory by its real path, as the gate resolves it.
    fn real_home() -> (TempDir, PathBuf) {
        let dir = data_dir();
        let home = dir.path().canonicalize().expect("a canonical home");
        (dir, home)
    }

    /// Moves the default transcript folder of `home` into a secret directory and
    /// leaves a link to it in its place, which the gate refuses.
    fn refuse_the_default_folder(home: &Path) {
        let refused = home.join(".ssh").join("claude");
        std::fs::create_dir_all(refused.parent().expect("a parent")).expect("a directory");
        std::fs::rename(home.join(".claude"), &refused).expect("a move");
        std::os::unix::fs::symlink(&refused, home.join(".claude")).expect("a link");
    }

    /// The rows that `sql`, of one text column, reads through the readers of `service`.
    fn rows(service: &IndexService, sql: &str) -> Vec<String> {
        let readers = service.readers().expect("readers");
        let reader = readers.get().expect("a reader");
        let mut statement = reader.connection().prepare(sql).expect("a statement");
        let rows = statement.query_map([], |row| row.get(0)).expect("rows");
        rows.collect::<Result<_, _>>().expect("the rows")
    }

    #[test]
    fn a_home_whose_only_transcript_folder_cannot_be_reached_fails_setup() {
        let (_dir, home) = real_home();
        let looped = home.join(".claude");
        std::os::unix::fs::symlink(&looped, &looped).expect("a link to itself");
        let dirs = no_roots(&home);
        let data = data_dir();
        assert_gate(
            dirs.as_ref(),
            data.path(),
            0,
            &["Unavailable(SymlinkLoop)", "Missing"],
        );
        let (service, sink) = run_over_dirs(data.path(), dirs);
        assert_setup_failed_without_a_pass(&service, &sink);
    }

    #[test]
    fn a_transcript_folder_in_a_closed_directory_fails_setup_where_permissions_apply() {
        let (_dir, home) = real_home();
        let closed = home.join("closed");
        write_a_transcript(&closed.join("claude"));
        std::os::unix::fs::symlink(closed.join("claude"), home.join(".claude")).expect("a link");
        let dirs = no_roots(&home);
        let data = data_dir();
        crate::testutil::set_mode(&closed, NO_ACCESS);
        let applies = std::fs::read_dir(&closed).is_err();
        let report = applies.then(|| gate_report(dirs.as_ref(), data.path()));
        let ran = applies.then(|| run_over_dirs(data.path(), dirs));
        crate::testutil::set_mode(&closed, OWNER_ONLY);
        let (Some((roots, states)), Some((service, sink))) = (report, ran) else {
            return;
        };
        assert_eq!(roots, 0);
        assert_eq!(states, ["Unavailable(PermissionDenied)", "Missing"]);
        assert_setup_failed_without_a_pass(&service, &sink);
    }

    #[test]
    fn a_transcript_folder_that_is_a_link_to_nothing_counts_as_missing() {
        let (_dir, home) = real_home();
        std::os::unix::fs::symlink(home.join("nowhere"), home.join(".claude")).expect("a link");
        let dirs = no_roots(&home);
        let data = data_dir();
        assert_gate(dirs.as_ref(), data.path(), 0, &["Missing", "Missing"]);
        let (service, sink) = run_over_dirs(data.path(), dirs);
        let status = service.status();
        assert_eq!((status.phase, status.failure), (IndexPhase::Ready, None));
        let phases = [
            IndexPhase::Scanning,
            IndexPhase::Indexing,
            IndexPhase::Ready,
        ];
        assert_eq!(sink.phases(), phases);
    }

    #[test]
    fn a_pass_with_one_root_accepted_and_one_refused_reads_the_accepted_one() {
        let (_dir, home) = real_home();
        write_a_transcript(&home.join(".claude"));
        let refused = home.join(".ssh").join("claude");
        write_a_transcript(&refused);
        let legacy = home.join(".config").join("claude");
        std::fs::create_dir_all(legacy.parent().expect("a parent")).expect("a directory");
        std::os::unix::fs::symlink(&refused, &legacy).expect("a link");
        let dirs = no_roots(&home);
        let data = data_dir();
        assert_gate(dirs.as_ref(), data.path(), 1, &["Denied"]);
        let (service, sink) = run_over_dirs(data.path(), dirs);
        let status = service.status();
        assert_eq!((status.phase, status.failure), (IndexPhase::Ready, None));
        let phases = [
            IndexPhase::Scanning,
            IndexPhase::Indexing,
            IndexPhase::Ready,
        ];
        assert_eq!(sink.phases(), phases);
        assert_eq!((status.roots.len(), status.files_total), (1, 1));
        assert_eq!(count(&service, "sources"), 1);
        assert_eq!(count(&service, FILES_OK), 1);
        assert_eq!(count(&service, UNSTAMPED), 0);
    }

    #[test]
    fn a_configuration_directory_that_is_no_path_of_a_root_beside_a_read_root_fails_nothing() {
        let (_dir, home) = real_home();
        write_a_transcript(&home.join(".claude"));
        let dirs = with_config_dir(&home, "relative/dir".into());
        let data = data_dir();
        assert_gate(
            dirs.as_ref(),
            data.path(),
            1,
            &["Invalid(InvalidPath)", "Missing"],
        );
        let (service, sink) = run_over_dirs(data.path(), dirs);
        let status = service.status();
        assert_eq!((status.phase, status.failure), (IndexPhase::Ready, None));
        let phases = [
            IndexPhase::Scanning,
            IndexPhase::Indexing,
            IndexPhase::Ready,
        ];
        assert_eq!(sink.phases(), phases);
        assert_eq!((status.roots.len(), status.files_total), (1, 1));
        assert_eq!(count(&service, FILES_OK), 1);
        assert_eq!(count(&service, UNSTAMPED), 0);
    }

    #[test]
    fn a_root_refused_after_an_earlier_pass_fails_setup_and_keeps_the_index_as_it_was() {
        let (_dir, home) = real_home();
        write_a_transcript(&home.join(".claude"));
        let data = data_dir();
        let (first, _) = run_over_dirs(data.path(), no_roots(&home));
        assert_eq!(first.status().phase, IndexPhase::Ready);
        assert_eq!(count(&first, FILES_OK), 1);
        let (files, sources) = (rows(&first, FILE_STATES), rows(&first, SOURCE_STAMPS));
        assert_eq!((files.len(), sources.len()), (1, 1));
        assert!(!sources[0].ends_with("none"), "{sources:?}");
        drop(first);
        refuse_the_default_folder(&home);
        assert_gate(
            no_roots(&home).as_ref(),
            data.path(),
            0,
            &["Denied", "Missing"],
        );
        // A copy of the lock of the first service, held a moment by a process that
        // another test starts, would open the index read-only: run again then.
        let (service, sink) = crate::testutil::retry_until_released(|| {
            let (service, sink) = run_over_dirs(data.path(), no_roots(&home));
            (!service.status().readonly).then_some((service, sink))
        });
        assert_setup_failed_without_a_pass(&service, &sink);
        assert_eq!(service.status().roots.len(), 1);
        assert_eq!(rows(&service, FILE_STATES), files);
        assert_eq!(rows(&service, SOURCE_STAMPS), sources);
        assert_eq!(count(&service, GONE_SESSIONS), 0);
        assert_eq!(count(&service, FILES_OK), 1);
    }
}
