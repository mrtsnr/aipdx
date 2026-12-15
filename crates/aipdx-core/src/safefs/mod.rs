//! The single file-opening gate.
//!
//! Every file the core reads is opened through [`SafeFs::open`]. Two questions are
//! answered separately:
//! - "Is this a transcript?" is decided on the requested (logical) path: it must be
//!   absolute, free of `..`, inside the `projects` directory of a known root and
//!   named like a transcript file, which ends in `.jsonl`. A request by any other
//!   name is refused before the file system is looked at. A symbolic link there is
//!   followed, so dotfile managers keep working; the file it leads to must carry a
//!   transcript name too, so a link cannot pass another file off as a transcript.
//! - "Is it safe to read?" is decided on the file actually opened. The path is
//!   resolved one component at a time and the deny list is applied to every location
//!   on the way, links included; the end of that resolution is opened without
//!   following links, and the opened handle must be that same file, at that same real
//!   path, a regular file with a single name and a bounded size. Checking the opened
//!   handle, not a path looked up earlier, closes the window in which a path could be
//!   swapped for a link to a secret.
//!
//! A directory of sources is listed ([`SafeFs::list_dir`]) under the same rules: it is
//! reached like a file, except that the name rules are for files and do not apply to
//! the directory itself, which is judged like every directory on the way, by the
//! denied directories only. The links in it are counted, not followed.
//!
//! Errors and debug output carry no path and no file content.

mod deny;
mod identity;
mod listing;
mod scan;
mod source;
mod sys;
#[cfg(all(test, unix))]
mod tests;
mod walk;

use std::fmt;
use std::fs::{self, File, Metadata};
use std::io::{self, IoSliceMut, Read, Seek, SeekFrom};
use std::path::{Component, Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use deny::Patterns;
pub use deny::{DenyContext, DenyList, fits_deny_context};
pub(crate) use listing::{DirState, ResolvedRoot, refuses_root, resolve_root};
pub use listing::{ListedFile, Listing, MAX_LIST_ENTRIES};
pub use source::SourceKind;
use walk::{Walked, ends_as_directory, walk};

/// Default upper bound of a readable file: far above the largest transcript seen.
pub const DEFAULT_MAX_FILE_BYTES: u64 = 1 << 30;
/// Longest accepted path in bytes (Linux `PATH_MAX`).
const MAX_PATH_BYTES: usize = 4096;
/// Longest accepted path component in bytes (`NAME_MAX`).
const MAX_NAME_BYTES: usize = 255;

/// Why the gate refused a file. Holds no path, so it is safe to log.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SafeFsError {
    /// The path is relative, contains `..`, or ends in a separator or a `.`
    /// component, which asks for a directory.
    InvalidPath,
    /// The path is not valid UTF-8.
    NonUtf8Path,
    /// The path or one of its components is too long.
    PathTooLong,
    /// The path is not a source of the requested kind: it is outside the roots, it is
    /// not named like a file of the kind, or a link leads it to a file that is not.
    NotAllowed,
    /// The path or the opened file is on the deny list.
    Denied,
    /// The file does not exist.
    NotFound,
    /// The file is not readable.
    PermissionDenied,
    /// Resolving the path ran into a cycle of symbolic links.
    SymlinkLoop,
    /// The file is a directory, FIFO, socket or device.
    NotRegularFile,
    /// The file has more than one name (hard link).
    MultipleLinks,
    /// The file is larger than the limit.
    TooLarge,
    /// The file changed between the checks and the opening.
    Changed,
    /// The platform offers no way to verify the opened file yet.
    Unsupported,
    /// The deny list context is incomplete: a location is missing, relative or
    /// contains `..`.
    InvalidContext,
    /// Any other input or output error.
    Io(io::ErrorKind),
}

impl fmt::Display for SafeFsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let text = match self {
            Self::InvalidPath => "the path is not absolute, contains `..` or asks for a directory",
            Self::NonUtf8Path => "the path is not valid UTF-8",
            Self::PathTooLong => "the path is too long",
            Self::NotAllowed => "the path is not a source file of the requested kind",
            Self::Denied => "the file is on the deny list",
            Self::NotFound => "the file does not exist",
            Self::PermissionDenied => "the file is not readable",
            Self::SymlinkLoop => "the path contains a cycle of symbolic links",
            Self::NotRegularFile => "the file is not a regular file",
            Self::MultipleLinks => "the file has more than one name",
            Self::TooLarge => "the file is larger than the limit",
            Self::Changed => "the file changed while it was being opened",
            Self::Unsupported => "opening files is not supported on this platform",
            Self::InvalidContext => "the deny list context is incomplete",
            Self::Io(kind) => return write!(f, "the file could not be opened: {kind}"),
        };
        f.write_str(text)
    }
}

impl std::error::Error for SafeFsError {}

/// Identity of a file or directory: its device and inode number, with its birth time
/// where the file system records one. A hard link shares all three. A file system
/// hands a freed inode number to the next new file; the birth time tells the two
/// apart, so a file removed and created again under the same name gets another key.
/// Where no birth time is recorded, keys compare by their numbers alone and such a
/// file can get the key of the one it replaced: an equal key then does not prove the
/// same file. Shown as `device:inode`, the form the index stores, without the birth
/// time; it names no path.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct FileKey {
    device: u64,
    inode: u64,
    born: Option<SystemTime>,
}

impl FileKey {
    const fn of(id: sys::FileId) -> Self {
        let (device, inode) = id.number();
        Self {
            device,
            inode,
            born: id.born(),
        }
    }

    /// A key with the given numbers and birth time, for tests that need no file.
    #[cfg(test)]
    pub(crate) const fn made_up(device: u64, inode: u64, born: Option<SystemTime>) -> Self {
        Self {
            device,
            inode,
            born,
        }
    }
}

impl fmt::Display for FileKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:{}", self.device, self.inode)
    }
}

impl fmt::Debug for FileKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, f)
    }
}

/// A file that passed every check, opened for reading.
///
/// It is read through [`Read`] and its read position moved through [`Seek`], by value
/// or, like a [`File`], through a shared reference; all reads and seeks share one
/// position in the file. Seeking only moves that position: the handle was opened for
/// reading, so no seek writes, grows or truncates the file, and seeking past the end
/// only makes the next read return nothing, or bytes written since the opening. The
/// gate never hands out the underlying [`File`]: that handle could also change the
/// permissions, times and locks of the file, and its debug output shows the path.
pub struct OpenedFile {
    file: File,
    real_path: PathBuf,
    len: u64,
    via_symlink: bool,
    key: FileKey,
    modified_ns: Option<i64>,
}

impl OpenedFile {
    /// The real path of the opened file, for display next to a linked source.
    pub fn real_path(&self) -> &Path {
        &self.real_path
    }

    /// Size in bytes when the file was opened.
    pub const fn len(&self) -> u64 {
        self.len
    }

    /// Tells whether the file is empty.
    pub const fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Tells whether the requested path reached the file through a symbolic link.
    pub const fn via_symlink(&self) -> bool {
        self.via_symlink
    }

    /// Identity of the opened file, taken from the opened handle. A caller that found
    /// the file by listing its directory compares it with the key of the listing: a
    /// different key means the name now leads to another file (see [`FileKey`] for
    /// what an equal key proves).
    pub const fn key(&self) -> FileKey {
        self.key
    }

    /// Modification time of the file when it was opened, in nanoseconds since the
    /// Unix epoch; `None` when the platform reports none, or for a time before the
    /// epoch or too far after it for 64 bits.
    pub const fn modified_ns(&self) -> Option<i64> {
        self.modified_ns
    }
}

impl Read for OpenedFile {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.file.read(buf)
    }

    fn read_vectored(&mut self, bufs: &mut [IoSliceMut<'_>]) -> io::Result<usize> {
        self.file.read_vectored(bufs)
    }

    fn read_to_end(&mut self, buf: &mut Vec<u8>) -> io::Result<usize> {
        self.file.read_to_end(buf)
    }

    fn read_to_string(&mut self, buf: &mut String) -> io::Result<usize> {
        self.file.read_to_string(buf)
    }
}

impl Read for &OpenedFile {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        (&self.file).read(buf)
    }

    fn read_vectored(&mut self, bufs: &mut [IoSliceMut<'_>]) -> io::Result<usize> {
        (&self.file).read_vectored(bufs)
    }

    fn read_to_end(&mut self, buf: &mut Vec<u8>) -> io::Result<usize> {
        (&self.file).read_to_end(buf)
    }

    fn read_to_string(&mut self, buf: &mut String) -> io::Result<usize> {
        (&self.file).read_to_string(buf)
    }
}

impl Seek for OpenedFile {
    fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
        self.file.seek(pos)
    }
}

impl Seek for &OpenedFile {
    fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
        (&self.file).seek(pos)
    }
}

impl fmt::Debug for OpenedFile {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OpenedFile")
            .field("len", &self.len)
            .field("via_symlink", &self.via_symlink)
            .finish_non_exhaustive()
    }
}

/// The gate. See the module documentation.
pub struct SafeFs {
    roots: Vec<PathBuf>,
    deny: DenyList,
    max_file_bytes: u64,
}

impl SafeFs {
    /// Creates the gate for the given configuration roots; each kind of source is read
    /// from its directory of them ([`SourceKind::dir`]). Each root must be an absolute
    /// path without `..`. The roots are added to the configuration roots of the deny
    /// list, so their secret directories are denied even when the deny list context
    /// missed them.
    ///
    /// # Errors
    /// [`SafeFsError::InvalidPath`] (or another path form error) for a root that is
    /// relative, contains `..`, is too long or is not UTF-8;
    /// [`SafeFsError::InvalidContext`] for a root that a denied location covers, as
    /// when a denied directory is a link to the home directory: every file would be
    /// refused.
    pub fn new(roots: &[PathBuf], mut deny: DenyList) -> Result<Self, SafeFsError> {
        let roots: Vec<PathBuf> = roots
            .iter()
            .map(|root| normalize(root))
            .collect::<Result<_, _>>()?;
        deny.add_config_dirs(&roots);
        let patterns = deny.resolve();
        if roots.iter().any(|root| covers_root(&patterns, root)) {
            return Err(SafeFsError::InvalidContext);
        }
        Ok(Self {
            roots,
            deny,
            max_file_bytes: DEFAULT_MAX_FILE_BYTES,
        })
    }

    /// Replaces the size limit.
    #[must_use]
    pub const fn with_max_file_bytes(mut self, max_file_bytes: u64) -> Self {
        self.max_file_bytes = max_file_bytes;
        self
    }

    /// Scans the denied directories again, links followed, and records the identity
    /// of every credential file as it is now. Each open records the credential files
    /// but does not scan. Call it whenever a watcher reports a change in a
    /// configuration root or a denied directory, and now and then while the
    /// application is idle: a secret linked or hard linked into place since the last
    /// scan is recognised only by its path or name until then. The identities found
    /// are kept until the application stops, as many as their bounded sets hold; a
    /// full set forgets the identity that went unseen longest (see [`DenyList`]).
    /// That holds for a source file that a denied directory links to as well: once the
    /// link is removed, a file created later in the directory it led to is read, but
    /// a file that was there while the link stood stays refused while its identity is
    /// kept.
    pub fn observe_denied_files(&self) {
        self.deny.observe_denied_files();
    }

    /// Opens a transcript file for reading after all checks: [`Self::open_source`]
    /// with [`SourceKind::Transcript`].
    ///
    /// # Errors
    /// The [`SafeFsError`] that names the first check the file failed.
    pub fn open(&self, path: &Path) -> Result<OpenedFile, SafeFsError> {
        self.open_source(SourceKind::Transcript, path)
    }

    /// Opens a source file of the given kind for reading after all checks. The deny
    /// list locations are resolved and the credential files observed again for each
    /// call.
    ///
    /// # Errors
    /// The [`SafeFsError`] that names the first check the file failed.
    pub fn open_source(&self, kind: SourceKind, path: &Path) -> Result<OpenedFile, SafeFsError> {
        self.deny.observe_credentials();
        let patterns = self.deny.resolve();
        let logical = self.check_logical(kind, path, &patterns)?;
        let walked = walk(&logical, |location, hop| patterns.denies_hop(location, hop))?;
        if !walked.meta.is_file() {
            return Err(SafeFsError::NotRegularFile);
        }
        if !kind.accepts(&walked.path) {
            return Err(SafeFsError::NotAllowed);
        }
        let handle = self.open_handle(&walked)?;
        read_handle(&logical, &walked, &handle)
    }

    /// Source decision on the requested path, before touching the file system: a path
    /// refused here gets the same answer whether or not it exists.
    fn check_logical(
        &self,
        kind: SourceKind,
        path: &Path,
        patterns: &Patterns,
    ) -> Result<PathBuf, SafeFsError> {
        let logical = normalize(path)?;
        // `normalize` drops a trailing separator or `.` component, either of which
        // asks for a directory.
        if ends_as_directory(path) {
            return Err(SafeFsError::InvalidPath);
        }
        let inside = |root: &PathBuf| {
            let dir = root.join(kind.dir());
            logical.starts_with(&dir) && logical != dir
        };
        if !self.roots.iter().any(inside) {
            return Err(SafeFsError::NotAllowed);
        }
        if patterns.denies(&logical) {
            return Err(SafeFsError::Denied);
        }
        if !kind.accepts(&logical) {
            return Err(SafeFsError::NotAllowed);
        }
        Ok(logical)
    }

    /// Opens the end of a resolution without following links and checks that the
    /// handle is the file the resolution found, and that it may be read.
    /// Where the platform reports no file identity, nothing is opened at all.
    fn open_handle(&self, walked: &Walked) -> Result<Handle, SafeFsError> {
        let expected = sys::facts(&walked.meta).map_err(from_io)?;
        let file = sys::open_handle(&walked.path).map_err(changed_since_resolution)?;
        let meta = file.metadata().map_err(from_io)?;
        if sys::facts(&meta).map_err(from_io)?.id != expected.id {
            return Err(SafeFsError::Changed);
        }
        let facts = self.check_handle(&meta)?;
        Ok(Handle {
            file,
            len: meta.len(),
            modified_ns: modified_ns(&meta),
            facts,
        })
    }

    fn check_handle(&self, meta: &Metadata) -> Result<sys::FileFacts, SafeFsError> {
        if !meta.is_file() {
            return Err(SafeFsError::NotRegularFile);
        }
        if meta.len() > self.max_file_bytes {
            return Err(SafeFsError::TooLarge);
        }
        let facts = sys::facts(meta).map_err(from_io)?;
        // No name left: the file was removed after the resolution found it.
        if facts.links == 0 {
            return Err(SafeFsError::Changed);
        }
        if facts.links > 1 {
            return Err(SafeFsError::MultipleLinks);
        }
        if self.deny.denies_identity(facts.id) {
            return Err(SafeFsError::Denied);
        }
        Ok(facts)
    }
}

/// A checked handle of a regular file.
struct Handle {
    file: File,
    len: u64,
    modified_ns: Option<i64>,
    facts: sys::FileFacts,
}

/// Tells whether a denied location covers a root or the directory of a source kind in
/// it, as given or with its links resolved: the gate refuses to be built for such a
/// root. The name rules for files do not apply.
fn covers_root(patterns: &Patterns, root: &Path) -> bool {
    let dirs = SourceKind::ALL.iter().map(|kind| root.join(kind.dir()));
    std::iter::once(root.to_path_buf())
        .chain(dirs)
        .any(|dir| patterns.covers(&dir))
}

/// Opens a checked handle for reading and confirms that the opened file still lives
/// at the real path the resolution found and checked.
fn read_handle(
    logical: &Path,
    walked: &Walked,
    handle: &Handle,
) -> Result<OpenedFile, SafeFsError> {
    let file = sys::reopen_for_reading(&handle.file).map_err(from_io)?;
    let real_path = sys::real_path(&file, &walked.path).map_err(changed_since_resolution)?;
    let real_path = normalize(&real_path)?;
    if !deny::same_location(&real_path, &walked.path) {
        return Err(SafeFsError::Changed);
    }
    // Without a handle-based lookup the real path was resolved from the name again.
    if cfg!(not(target_os = "linux")) {
        let named = fs::metadata(&real_path).map_err(changed_since_resolution)?;
        let named = sys::facts(&named).map_err(from_io)?;
        if named.id != handle.facts.id {
            return Err(SafeFsError::Changed);
        }
    }
    Ok(OpenedFile {
        via_symlink: real_path != logical,
        file,
        real_path,
        len: handle.len,
        key: FileKey::of(handle.facts.id),
        modified_ns: handle.modified_ns,
    })
}

/// Modification time in nanoseconds since the Unix epoch; `None` when the platform
/// reports none, or for a time before the epoch or too far after it for 64 bits.
fn modified_ns(meta: &Metadata) -> Option<i64> {
    let since_epoch = meta.modified().ok()?.duration_since(UNIX_EPOCH).ok()?;
    i64::try_from(since_epoch.as_nanos()).ok()
}

/// Checks the form of a path and drops its `.` components.
fn normalize(path: &Path) -> Result<PathBuf, SafeFsError> {
    let text = path.to_str().ok_or(SafeFsError::NonUtf8Path)?;
    if text.len() > MAX_PATH_BYTES {
        return Err(SafeFsError::PathTooLong);
    }
    if !path.is_absolute() {
        return Err(SafeFsError::InvalidPath);
    }
    let mut normalized = PathBuf::new();
    for component in path.components() {
        match component {
            Component::ParentDir => return Err(SafeFsError::InvalidPath),
            Component::Normal(name) if name.len() > MAX_NAME_BYTES => {
                return Err(SafeFsError::PathTooLong);
            }
            other => normalized.push(other),
        }
    }
    Ok(normalized)
}

/// Maps an error met at the real path the resolution found. That path held the file
/// and no link, so a file that is gone, or a link that the platform refuses to open
/// without following (a cycle error under `O_NOFOLLOW`), means the path changed.
fn changed_since_resolution(error: io::Error) -> SafeFsError {
    match from_io(error) {
        SafeFsError::NotFound | SafeFsError::SymlinkLoop => SafeFsError::Changed,
        other => other,
    }
}

fn from_io(error: io::Error) -> SafeFsError {
    if sys::is_symlink_loop(&error) {
        return SafeFsError::SymlinkLoop;
    }
    match error.kind() {
        io::ErrorKind::NotFound => SafeFsError::NotFound,
        io::ErrorKind::PermissionDenied => SafeFsError::PermissionDenied,
        io::ErrorKind::InvalidFilename => SafeFsError::PathTooLong,
        io::ErrorKind::Unsupported => SafeFsError::Unsupported,
        kind => SafeFsError::Io(kind),
    }
}
