//! Listing of a source directory, and resolution of a configuration root.
//!
//! A listing tells what one directory holds without following the links in it: a
//! link is counted, never entered or described. The directory itself is reached like
//! a file the gate opens: its path is resolved one component at a time with the deny
//! list applied to every location on the way, and the directory opened must be the
//! one that resolution found. The name rules are for files: the directory itself is
//! judged like every directory on the way, by the denied directories only, so each
//! directory a listing returns can be listed in turn while it stays in place. A link
//! in its last place is still judged by its own name. Entries the gate refuses are
//! counted, not named (see [`Listing`]). Only regular files named like a source of
//! the kind are looked at more closely.
//!
//! Linux reads the entries from the checked handle, so a swap of the path after the
//! opening changes nothing. Other Unix systems read the directory by its path again,
//! and the listing counts only when that path, its last link not followed, named the
//! checked directory both before and after the reading. A directory swapped in and
//! back while it is read goes unseen: the names of its subdirectories and the names,
//! sizes, times and keys of its files named like a source can come back, those of a
//! denied directory too, because the deny rules for the entries are applied to the
//! checked path, not to the directory actually read. No file is opened.
//!
//! Resolving a root follows its links to the directory it reaches, before the gate is
//! built from the real paths of the roots. It reads no file, and no directory either.

use std::fmt;
use std::fs::{self, DirEntry, File, ReadDir};
use std::io;
use std::path::{Path, PathBuf};

use super::deny::{Patterns, same_location};
use super::walk::{Hop, Walked, walk};
use super::{
    DenyList, FileKey, SafeFs, SafeFsError, SourceKind, changed_since_resolution, covers_root,
    from_io, modified_ns, normalize, sys,
};

#[cfg(all(test, unix))]
mod tests;

/// Most entries looked at in one directory; past it the listing says it is incomplete.
pub const MAX_LIST_ENTRIES: usize = 1 << 16;

/// A source file found by a listing, links not followed.
#[derive(Clone)]
pub struct ListedFile {
    /// The name of the file in its directory.
    pub name: String,
    /// Size in bytes when the directory was listed.
    pub len: u64,
    /// Modification time when the directory was listed, in nanoseconds since the Unix
    /// epoch; `None` when the platform reports none, or for a time before the epoch or
    /// too far after it for 64 bits.
    pub modified_ns: Option<i64>,
    /// Identity of the file: an opened file with another key is not this one.
    pub key: FileKey,
}

impl fmt::Debug for ListedFile {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ListedFile")
            .field("len", &self.len)
            .field("modified_ns", &self.modified_ns)
            .field("key", &self.key)
            .finish_non_exhaustive()
    }
}

/// What one directory holds, names in byte order.
pub struct Listing {
    /// Identity of the directory, read from the handle the gate opened it with: the
    /// directory whose entries these are. Where the directory is read by its path
    /// (Unix systems other than Linux), a directory swapped in and back while it is
    /// read goes unseen and its entries come back under this key; see the module
    /// notes.
    pub key: FileKey,
    /// Names of the directories in it that are not links.
    pub dirs: Vec<String>,
    /// Regular files named like a source of the kind.
    pub files: Vec<ListedFile>,
    /// Symbolic links, which are not followed, those to a denied location included.
    pub links: u32,
    /// Directories in a denied location, and files named like a source of the kind
    /// that the gate would not open: denied by name or by identity, or with more than
    /// one name (hard links).
    pub denied: u32,
    /// Files of other names, denied names among them, and FIFOs, sockets and devices.
    pub other: u32,
    /// Entries named like a source of the kind that come back neither among `files`
    /// nor among `dirs`, unnamed: links, entries the gate refuses, FIFOs, sockets and
    /// devices. Each is counted under `links`, `denied` or `other` as well; an entry
    /// that went away is counted under `vanished` alone.
    pub withheld: u32,
    /// Entries whose names are not valid UTF-8.
    pub non_utf8: u32,
    /// Entries that went away or could not be read while the directory was listed.
    pub vanished: u32,
    /// The directory holds more than [`MAX_LIST_ENTRIES`] entries; the rest went unseen.
    pub truncated: bool,
}

impl fmt::Debug for Listing {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Listing")
            .field("key", &self.key)
            .field("dirs", &self.dirs.len())
            .field("files", &self.files.len())
            .field("links", &self.links)
            .field("denied", &self.denied)
            .field("other", &self.other)
            .field("withheld", &self.withheld)
            .field("non_utf8", &self.non_utf8)
            .field("vanished", &self.vanished)
            .field("truncated", &self.truncated)
            .finish()
    }
}

/// State of a directory that a configuration root holds.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum DirState {
    /// The directory, links followed.
    Present {
        /// Identity of the directory reached.
        key: FileKey,
        /// The name in the root is a symbolic link.
        is_link: bool,
    },
    /// Nothing carries the name; a link whose target is missing is unavailable instead.
    Missing,
    /// The directory cannot be reached or is not a directory.
    Unavailable(SafeFsError),
}

/// A configuration root resolved once per pass: its real path and identity, and the
/// state of its transcript directory, as they were when it was resolved.
pub(crate) struct ResolvedRoot {
    /// The path with every link resolved, as the gate wants its roots.
    pub(crate) real_path: PathBuf,
    /// Identity of the directory reached.
    pub(crate) key: FileKey,
    /// The last component of the given path is a symbolic link.
    pub(crate) is_link: bool,
    /// The directory of the transcripts below the real path.
    pub(crate) transcript_dir: DirState,
}

impl fmt::Debug for ResolvedRoot {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ResolvedRoot")
            .field("key", &self.key)
            .field("is_link", &self.is_link)
            .field("transcript_dir", &self.transcript_dir)
            .finish_non_exhaustive()
    }
}

/// Resolves a configuration root: checks the form of the path, follows its links and
/// reads the real path and identity of the directory it reaches, and the identity of
/// the transcript directory in it. Reads no file.
///
/// This is not a gate. For any path it is given, it tells whether something exists
/// there, whether that is a directory and, if so, its real path and identity, and the
/// state and identity of the transcript directory in it. It does not consult the deny
/// list: call it only with the configuration roots, ask [`refuses_root`] whether the
/// gate refuses one, and build the gate, which applies the deny list, from the real
/// paths it returns.
///
/// # Errors
/// The path form errors ([`SafeFsError::InvalidPath`], [`SafeFsError::NonUtf8Path`],
/// [`SafeFsError::PathTooLong`]), also for the real path; [`SafeFsError::NotFound`]
/// when the root or the target of its link is missing;
/// [`SafeFsError::PermissionDenied`]; [`SafeFsError::SymlinkLoop`];
/// [`SafeFsError::Io`] with [`io::ErrorKind::NotADirectory`];
/// [`SafeFsError::Unsupported`] where the platform reports no file identities.
pub(crate) fn resolve_root(path: &Path) -> Result<ResolvedRoot, SafeFsError> {
    let root = resolve_dir(&normalize(path)?)?;
    let transcript_dir = dir_state(&root.real_path.join(SourceKind::Transcript.dir()));
    Ok(ResolvedRoot {
        real_path: root.real_path,
        key: root.key,
        is_link: root.is_link,
        transcript_dir,
    })
}

/// Tells whether the gate refuses a configuration root, given by its real path, by the
/// checks the gate makes: [`SafeFs::new`] refuses a gate built from it, or
/// [`SafeFs::list_dir`] refuses its transcript directory for a denied location on the
/// way there or a link there named like a denied file. Like the gate, it does not judge
/// the root or the transcript directory itself by the name rules for files. It
/// resolves the way to the transcript directory again and reads no file or directory.
///
/// The answer is the gate's on one condition: `deny` comes from a context that names
/// every candidate root among its configuration roots except those whose path the
/// context cannot take (see [`DenyContext`](super::DenyContext)), candidates that
/// [`resolve_roots`](crate::index::scan::resolve_roots) never accepts. [`SafeFs::new`]
/// adds the roots it is built from to the configuration roots of its deny list, which
/// denies their secret directories (such as `state`); this function adds nothing. When
/// the context leaves out a root that is then accepted, a root whose transcript
/// directory leads into a secret directory of that root, its own included, is not
/// refused here, and [`SafeFs::new`] then refuses the gate built from the accepted
/// roots: no root is read.
pub(crate) fn refuses_root(deny: &DenyList, real_path: &Path) -> bool {
    let patterns = deny.resolve();
    let transcript_dir = real_path.join(SourceKind::Transcript.dir());
    covers_root(&patterns, real_path)
        || walk_to_dir(&transcript_dir, &patterns).is_err_and(|error| error == SafeFsError::Denied)
}

impl SafeFs {
    /// Lists a directory inside the directory of a source kind of one of the roots, the
    /// kind's directory itself included. The path is resolved like the path of a file
    /// the gate opens, the deny list applied to every location on the way, and must
    /// stay inside that directory with its links followed; links inside the listed
    /// directory are counted, not followed. The directory itself is judged by the
    /// denied directories only, not by the name rules for files.
    ///
    /// # Errors
    /// The path form errors of [`Self::open_source`]; [`SafeFsError::NotAllowed`]
    /// outside the directories of the kind, also when a link leads out of them;
    /// [`SafeFsError::Denied`];
    /// [`SafeFsError::NotFound`]; [`SafeFsError::PermissionDenied`];
    /// [`SafeFsError::SymlinkLoop`]; [`SafeFsError::Changed`] when the path changed
    /// while it was being opened, or, where the directory is read by its path, while
    /// it was being read; [`SafeFsError::Io`] with
    /// [`io::ErrorKind::NotADirectory`]; [`SafeFsError::Unsupported`] where the
    /// platform reports no file identities.
    pub fn list_dir(&self, kind: SourceKind, dir: &Path) -> Result<Listing, SafeFsError> {
        self.list_bounded(kind, dir, MAX_LIST_ENTRIES)
    }

    /// [`Self::list_dir`] that looks at no more than `limit` entries.
    fn list_bounded(
        &self,
        kind: SourceKind,
        dir: &Path,
        limit: usize,
    ) -> Result<Listing, SafeFsError> {
        let opened = self.open_listed_dir(kind, dir)?;
        self.list_opened(kind, opened, limit)
    }

    /// Resolves a requested directory like [`Self::list_dir`] and opens it, checked to
    /// be the directory the resolution found.
    fn open_listed_dir(&self, kind: SourceKind, dir: &Path) -> Result<OpenedDir, SafeFsError> {
        self.deny.observe_credentials();
        let patterns = self.deny.resolve();
        let walked = self.reach_dir(kind, dir, &patterns)?;
        let (handle, key) = open_dir(&walked)?;
        Ok(OpenedDir {
            walked,
            patterns,
            handle,
            key,
        })
    }

    /// Lists an opened directory, no more than `limit` entries. Linux reads the
    /// entries from its handle, whatever its path names now.
    fn list_opened(
        &self,
        kind: SourceKind,
        opened: OpenedDir,
        limit: usize,
    ) -> Result<Listing, SafeFsError> {
        let OpenedDir {
            walked,
            patterns,
            handle,
            key,
        } = opened;
        let read = || {
            let entries = sys::read_dir(&handle, &walked.path).map_err(changed_since_resolution)?;
            self.add_entries(kind, &walked.path, &patterns, entries, limit, key)
        };
        let mut listing = if cfg!(target_os = "linux") {
            read()?
        } else {
            let checked = sys::facts(&walked.meta).map_err(from_io)?.id;
            read_between_looks(checked, || named_id(&walked.path), read)?
        };
        listing.dirs.sort_unstable();
        listing
            .files
            .sort_unstable_by(|left, right| left.name.cmp(&right.name));
        Ok(listing)
    }

    /// Sorts the entries of the directory at the real path `dir`, whose identity is
    /// `key`, into a listing, no more than `limit` of them.
    fn add_entries(
        &self,
        kind: SourceKind,
        dir: &Path,
        patterns: &Patterns,
        entries: ReadDir,
        limit: usize,
        key: FileKey,
    ) -> Result<Listing, SafeFsError> {
        let mut listing = Listing {
            key,
            dirs: Vec::new(),
            files: Vec::new(),
            links: 0,
            denied: 0,
            other: 0,
            withheld: 0,
            non_utf8: 0,
            vanished: 0,
            truncated: false,
        };
        for (index, entry) in entries.enumerate() {
            if index == limit {
                listing.truncated = true;
                break;
            }
            match entry {
                Ok(entry) => self.add_entry(kind, dir, patterns, &entry, &mut listing)?,
                Err(_) => listing.vanished += 1,
            }
        }
        Ok(listing)
    }

    /// Resolves a requested directory. It must lie in the directory of the kind of a
    /// root, both as requested and with its links followed: a link on the way may lead
    /// to the real place of that directory, as when the directory of the kind is a
    /// link, but not out of it.
    fn reach_dir(
        &self,
        kind: SourceKind,
        dir: &Path,
        patterns: &Patterns,
    ) -> Result<Walked, SafeFsError> {
        let logical = normalize(dir)?;
        let kind_dir = self
            .roots
            .iter()
            .map(|root| root.join(kind.dir()))
            .find(|kind_dir| logical.starts_with(kind_dir))
            .ok_or(SafeFsError::NotAllowed)?;
        let walked = walk_to_dir(&logical, patterns)?;
        let denied = |location: &Path, hop| patterns.denies_hop_to_dir(location, hop);
        if !walked.path.starts_with(walk(&kind_dir, denied)?.path) {
            return Err(SafeFsError::NotAllowed);
        }
        Ok(walked)
    }

    /// Sorts one entry of the directory at the real path `dir` into the listing.
    fn add_entry(
        &self,
        kind: SourceKind,
        dir: &Path,
        patterns: &Patterns,
        entry: &DirEntry,
        listing: &mut Listing,
    ) -> Result<(), SafeFsError> {
        let Ok(name) = entry.file_name().into_string() else {
            listing.non_utf8 += 1;
            return Ok(());
        };
        let Ok(file_type) = entry.file_type() else {
            listing.vanished += 1;
            return Ok(());
        };
        let path = dir.join(&name);
        let named = kind.accepts(&path);
        if file_type.is_symlink() {
            listing.links += 1;
        } else if file_type.is_dir() {
            if !patterns.denies_hop(&path, Hop::Directory) {
                listing.dirs.push(name);
                return Ok(());
            }
            listing.denied += 1;
        } else if !file_type.is_file() || !named {
            listing.other += 1;
        } else if patterns.denies(&path) {
            listing.denied += 1;
        } else {
            return self.add_file(name, entry, listing);
        }
        listing.withheld += u32::from(named);
        Ok(())
    }

    /// Adds a regular file named like a source, unless the gate would refuse to open
    /// it for its identity or for its hard links.
    fn add_file(
        &self,
        name: String,
        entry: &DirEntry,
        listing: &mut Listing,
    ) -> Result<(), SafeFsError> {
        // Taken without following links; a name that no longer holds a regular file
        // changed since the directory was read.
        let meta = match entry.metadata() {
            Ok(meta) if meta.is_file() => meta,
            _ => {
                listing.vanished += 1;
                return Ok(());
            }
        };
        let facts = sys::facts(&meta).map_err(from_io)?;
        if facts.links > 1 || self.deny.denies_identity(facts.id) {
            listing.denied += 1;
            listing.withheld += 1;
            return Ok(());
        }
        listing.files.push(ListedFile {
            name,
            len: meta.len(),
            modified_ns: modified_ns(&meta),
            key: FileKey::of(facts.id),
        });
        Ok(())
    }
}

/// A directory reached for a listing and opened: the handle, checked to be the
/// directory the resolution found, with its identity, and what the resolution found
/// and judged on the way. It has no `Debug`, so no path can show.
struct OpenedDir {
    walked: Walked,
    patterns: Patterns,
    handle: File,
    key: FileKey,
}

/// Resolves a requested directory, a checked absolute path, with the deny list applied
/// to every location on the way. The name rules are for files: the directory itself is
/// judged like every directory on the way, by the denied directories only.
fn walk_to_dir(logical: &Path, patterns: &Patterns) -> Result<Walked, SafeFsError> {
    if patterns.denies_hop(logical, Hop::Directory) {
        return Err(SafeFsError::Denied);
    }
    walk(logical, |location, hop| {
        patterns.denies_hop_to_dir(location, hop)
    })
}

/// Opens the directory a resolution ended at without following a link in its last
/// component, and checks that the handle is the directory the resolution found, at
/// the real path it checked. Returns the handle and the identity read from it.
fn open_dir(walked: &Walked) -> Result<(File, FileKey), SafeFsError> {
    if !walked.meta.is_dir() {
        return Err(SafeFsError::Io(io::ErrorKind::NotADirectory));
    }
    let expected = sys::facts(&walked.meta).map_err(from_io)?;
    let handle = sys::open_handle(&walked.path).map_err(changed_since_resolution)?;
    let meta = handle.metadata().map_err(from_io)?;
    let opened = sys::facts(&meta).map_err(from_io)?.id;
    if !meta.is_dir() || opened != expected.id {
        return Err(SafeFsError::Changed);
    }
    let real_path = sys::real_path(&handle, &walked.path).map_err(changed_since_resolution)?;
    if !same_location(&real_path, &walked.path) {
        return Err(SafeFsError::Changed);
    }
    Ok((handle, FileKey::of(opened)))
}

/// Runs `read` between two looks at what the path of a directory names, and keeps
/// what it read only when both looks found the directory the checks were made on.
fn read_between_looks<T>(
    checked: sys::FileId,
    look: impl Fn() -> Result<sys::FileId, SafeFsError>,
    read: impl FnOnce() -> Result<T, SafeFsError>,
) -> Result<T, SafeFsError> {
    if look()? != checked {
        return Err(SafeFsError::Changed);
    }
    let read = read()?;
    if look()? != checked {
        return Err(SafeFsError::Changed);
    }
    Ok(read)
}

/// Identity of what a path names now, a link in its last component not followed.
fn named_id(path: &Path) -> Result<sys::FileId, SafeFsError> {
    let meta = fs::symlink_metadata(path).map_err(changed_since_resolution)?;
    Ok(sys::facts(&meta).map_err(from_io)?.id)
}

/// A directory reached with its links followed.
struct ResolvedDir {
    real_path: PathBuf,
    key: FileKey,
    is_link: bool,
}

/// Follows the links of a checked absolute path to a directory.
fn resolve_dir(path: &Path) -> Result<ResolvedDir, SafeFsError> {
    let is_link = fs::symlink_metadata(path)
        .map_err(from_io)?
        .file_type()
        .is_symlink();
    let real_path = normalize(&fs::canonicalize(path).map_err(from_io)?)?;
    let meta = fs::metadata(&real_path).map_err(from_io)?;
    if !meta.is_dir() {
        return Err(SafeFsError::Io(io::ErrorKind::NotADirectory));
    }
    let key = FileKey::of(sys::facts(&meta).map_err(from_io)?.id);
    Ok(ResolvedDir {
        real_path,
        key,
        is_link,
    })
}

/// The state of a directory of a root: missing only when nothing carries its name.
fn dir_state(path: &Path) -> DirState {
    match resolve_dir(path) {
        Ok(dir) => DirState::Present {
            key: dir.key,
            is_link: dir.is_link,
        },
        Err(SafeFsError::NotFound)
            if fs::symlink_metadata(path)
                .is_err_and(|error| error.kind() == io::ErrorKind::NotFound) =>
        {
            DirState::Missing
        }
        Err(error) => DirState::Unavailable(error),
    }
}
