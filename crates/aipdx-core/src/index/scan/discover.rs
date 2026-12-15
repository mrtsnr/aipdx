//! The main session transcripts of the accepted roots.

use std::fmt;
use std::path::{Path, PathBuf};

use super::{AcceptedRoot, ScanError};
use crate::safefs::{FileKey, Listing, SafeFs, SafeFsError, SourceKind};

#[cfg(test)]
mod tests;

/// Length of a session identifier, and the places of the hyphens in it.
const SESSION_ID_LEN: usize = 36;
const SESSION_ID_HYPHENS: [usize; 4] = [8, 13, 18, 23];
/// Name ending of a transcript.
const TRANSCRIPT_SUFFIX: &str = ".jsonl";
/// What follows the session identifier in the name of a set-aside copy.
const BACKUP_MARK: &str = ".orphaned-";
/// Separator of the parts of a path below a root, on every platform.
pub(super) const REL_PATH_SEPARATOR: &str = "/";

/// A root accepted for reading, with the number under which the index keeps it.
#[derive(Debug)]
pub struct ScanRoot {
    /// Number of the source of the root in the index.
    pub source_id: i64,
    /// The root.
    pub root: AcceptedRoot,
}

/// How completely the transcript directory of a root was listed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ListingState {
    /// Every entry of the transcript directory was looked at.
    Complete,
    /// The root holds no transcript directory: nothing carried its name when the root
    /// was accepted, and none was found when it was to be listed.
    TranscriptDirMissing,
    /// The transcript directory could not be listed, or it is no longer the directory
    /// the root was accepted with ([`SafeFsError::Changed`]); nothing was listed.
    ///
    /// A transcript directory not found although its name was carried when the root
    /// was accepted is unavailable with [`SafeFsError::NotFound`], not missing: a link
    /// whose target is missing, as on a drive that is not mounted, or a directory
    /// removed since the root was accepted.
    ///
    /// A transcript directory the root did not hold when it was accepted, or one
    /// removed and created again since, stays [`SafeFsError::Changed`] on every pass
    /// with the same roots; it is listed once the roots are resolved again and its
    /// root is accepted.
    Unavailable(SafeFsError),
    /// Some entries of the transcript directory went unseen or unnamed: too many
    /// entries, links, denied entries, or entries that went away while it was listed.
    /// What is missing from a project directory this pass listed whole is still gone;
    /// only of a project directory this pass did not see, or did not list whole (one
    /// in `unlisted_slugs`), can nothing be told.
    Incomplete,
}

/// Size, modification time and identity of a file when its directory was listed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Observed {
    /// Size in bytes.
    pub len: u64,
    /// Modification time in nanoseconds since the Unix epoch, when known.
    pub modified_ns: Option<i64>,
    /// Identity: a file opened later with another key is not this one.
    pub key: FileKey,
}

/// A main session transcript found by a listing.
pub struct DiscoveredFile {
    /// Path below the root, with `/` between the parts on every platform.
    pub rel_path: String,
    /// Path below the real path of the root, to open through the gate.
    pub path: PathBuf,
    /// What the listing saw of the file.
    pub observed: Observed,
}

impl fmt::Debug for DiscoveredFile {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DiscoveredFile")
            .field("observed", &self.observed)
            .finish_non_exhaustive()
    }
}

/// What the listings of a root held besides the main session transcripts, and how many
/// of its directories were not listed whole.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DiscoveryCounts {
    /// Directories next to the transcripts of a project, not entered: those of the
    /// subagents and tool results of a session, and memory.
    pub side_dirs: u64,
    /// Set-aside copies of a transcript named `<session id>.orphaned-<…>.jsonl`. A copy
    /// named `<session id>.jsonl.superseded-<…>` does not end like a transcript, so the
    /// gate lists it without its name, and it counts among `other_files`.
    pub backup_copies: u64,
    /// Other files: other names, set-aside copies the gate lists without their names,
    /// files directly in the transcript directory, FIFOs, sockets and devices.
    pub other_files: u64,
    /// Symbolic links, which are not followed.
    pub links: u64,
    /// Entries the gate refuses, counted without names.
    pub denied: u64,
    /// Entries whose names are not valid UTF-8.
    pub non_utf8: u64,
    /// Entries that went away or could not be read while they were listed.
    pub vanished: u64,
    /// Transcript directories not listed whole, at most one for each root: one in the
    /// state [`ListingState::Unavailable`], of which nothing was listed, or
    /// [`ListingState::Incomplete`], listed in part (more entries than the limit, a
    /// link, a denied entry, or an entry that went away while it was listed).
    ///
    /// The project directories such a listing leaves out count only through their
    /// transcript directory here, not in [`Self::unlisted_project_dirs`]: all those
    /// of a transcript directory not listed at all, whose number is not known, and
    /// those behind a link, a denied entry or the entry limit. A root without a
    /// transcript directory, [`ListingState::TranscriptDirMissing`], counts none, and
    /// no row below it is marked gone: these counts do not tell it from a root whose
    /// transcript directory is empty. A transcript directory that is a link whose
    /// target is missing, or that was removed after its root was accepted, is not
    /// missing but could not be listed, and counts here.
    pub unlisted_transcript_dirs: u64,
    /// Project directories that the listing of their transcript directory named, but
    /// whose main session transcripts may not all have been seen: they could not be
    /// listed, or held more entries than the limit, an entry that went away, or an
    /// entry named like a transcript that came back unnamed. These are the names of
    /// [`SourceDiscovery::unlisted_slugs`], each counted once.
    ///
    /// A project directory the listing did not name is not counted here: one of a
    /// transcript directory not listed whole counts only through
    /// [`Self::unlisted_transcript_dirs`], and one whose name is not valid UTF-8,
    /// whose transcripts are never seen, counts only among the entries of
    /// [`Self::non_utf8`]. Both counts at zero therefore do not tell on their own that
    /// every main session transcript was seen; that also takes no project directory
    /// among [`Self::non_utf8`], which counts files as well, so a `non_utf8` above
    /// zero leaves it open.
    pub unlisted_project_dirs: u64,
}

impl DiscoveryCounts {
    /// Adds the counts of a listing that are not files of the kind.
    fn add(&mut self, listing: &Listing) {
        self.other_files += u64::from(listing.other);
        self.links += u64::from(listing.links);
        self.denied += u64::from(listing.denied);
        self.non_utf8 += u64::from(listing.non_utf8);
        self.vanished += u64::from(listing.vanished);
    }

    /// Adds the counts of another root.
    pub(super) fn add_counts(&mut self, other: &Self) {
        let Self {
            side_dirs,
            backup_copies,
            other_files,
            links,
            denied,
            non_utf8,
            vanished,
            unlisted_transcript_dirs,
            unlisted_project_dirs,
        } = *other;
        self.side_dirs += side_dirs;
        self.backup_copies += backup_copies;
        self.other_files += other_files;
        self.links += links;
        self.denied += denied;
        self.non_utf8 += non_utf8;
        self.vanished += vanished;
        self.unlisted_transcript_dirs += unlisted_transcript_dirs;
        self.unlisted_project_dirs += unlisted_project_dirs;
    }
}

/// The transcripts found in one root.
///
/// A transcript that an earlier pass found and `files` lacks is gone when its project
/// directory is in `seen_slugs` and not in `unlisted_slugs`, or, in the state
/// [`ListingState::Complete`] only, when its project directory is not in `seen_slugs`
/// either. Nothing else tells that a transcript is gone.
pub struct SourceDiscovery {
    /// Number of the source of the root in the index.
    pub source_id: i64,
    /// How completely the transcript directory was listed.
    pub state: ListingState,
    /// The main session transcripts, in the byte order of their relative paths.
    pub files: Vec<DiscoveredFile>,
    /// Names of the project directories the listing of the transcript directory
    /// returned, in byte order, those in `unlisted_slugs` among them.
    pub seen_slugs: Vec<String>,
    /// Names of the project directories whose main session transcripts may not all
    /// have been seen: they could not be listed, or held more entries than the limit,
    /// an entry that went away, or an entry named like a transcript that came back
    /// unnamed (a link, a file the gate refuses, or no regular file).
    pub unlisted_slugs: Vec<String>,
    /// What the listings held besides the main session transcripts, and how many
    /// directories were not listed whole.
    pub counts: DiscoveryCounts,
}

impl fmt::Debug for SourceDiscovery {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SourceDiscovery")
            .field("source_id", &self.source_id)
            .field("state", &self.state)
            .field("files", &self.files.len())
            .field("seen_slugs", &self.seen_slugs.len())
            .field("unlisted_slugs", &self.unlisted_slugs.len())
            .field("counts", &self.counts)
            .finish()
    }
}

/// The transcripts found in each root, in the order of the roots.
#[derive(Debug)]
pub struct Discovery {
    /// One entry per root.
    pub sources: Vec<SourceDiscovery>,
}

/// Lists the transcript directory of each root and each project directory in it, and
/// keeps the main session transcripts. Directories in a project directory are not
/// entered, and links are not followed. A transcript directory that is no longer the
/// one its root was accepted with is not listed. The gate scans its denied
/// directories once first, so a secret moved next to the transcripts since it was
/// last seen is still recognised. The counts of each root tell whether its transcript
/// directory, and how many of the project directories that listing named, were not
/// listed whole; [`DiscoveryCounts::unlisted_project_dirs`] tells what they leave out.
/// A transcript directory not found is missing only if nothing carried its name when
/// its root was accepted; otherwise, as for a link whose target is missing, it could
/// not be listed.
///
/// The roots hold for one pass: resolve them again with
/// [`resolve_roots`](super::resolve_roots) before every pass, and build the gate from
/// the roots accepted then. A transcript directory that appeared, or was removed and
/// created again or replaced, after the roots were resolved is reported
/// [`ListingState::Unavailable`] with [`SafeFsError::Changed`] on every pass until
/// the roots are resolved again, which accepts or refuses its root afresh.
///
/// # Errors
/// [`ScanError::Unsupported`] where the gate cannot tell files apart.
pub fn discover(gate: &SafeFs, roots: &[ScanRoot]) -> Result<Discovery, ScanError> {
    gate.observe_denied_files();
    let sources = roots
        .iter()
        .map(|root| discover_root(gate, root).map(count_unlisted))
        .collect::<Result<_, _>>()?;
    Ok(Discovery { sources })
}

/// Tells whether a name is that of a main session transcript: a session identifier
/// (hexadecimal digits in either case, with hyphens in the identifier's places)
/// followed by the lowercase transcript ending.
fn is_main_transcript_name(name: &str) -> bool {
    name.strip_suffix(TRANSCRIPT_SUFFIX)
        .is_some_and(|stem| is_session_id(stem.as_bytes()))
}

/// Tells whether a name is that of a set-aside copy of a session transcript.
fn is_backup_copy_name(name: &str) -> bool {
    let bytes = name.as_bytes();
    bytes.get(..SESSION_ID_LEN).is_some_and(is_session_id)
        && bytes[SESSION_ID_LEN..].starts_with(BACKUP_MARK.as_bytes())
        && name.ends_with(TRANSCRIPT_SUFFIX)
}

/// Lists the transcript directory of one root and the project directories in it.
fn discover_root(gate: &SafeFs, root: &ScanRoot) -> Result<SourceDiscovery, ScanError> {
    let transcript_dir = root.root.real_path().join(SourceKind::Transcript.dir());
    let mut source = SourceDiscovery {
        source_id: root.source_id,
        state: ListingState::Complete,
        files: Vec::new(),
        seen_slugs: Vec::new(),
        unlisted_slugs: Vec::new(),
        counts: DiscoveryCounts::default(),
    };
    let listing = match list(gate, &transcript_dir)? {
        Ok(listing) if Some(listing.key) == root.root.transcript_dir_key() => listing,
        Ok(_) => {
            source.state = ListingState::Unavailable(SafeFsError::Changed);
            return Ok(source);
        }
        Err(SafeFsError::NotFound) if root.root.transcript_dir_missing() => {
            source.state = ListingState::TranscriptDirMissing;
            return Ok(source);
        }
        Err(error) => {
            source.state = ListingState::Unavailable(error);
            return Ok(source);
        }
    };
    source.counts.add(&listing);
    source.counts.other_files += count(listing.files.len());
    if !transcript_dir_is_whole(&listing) {
        source.state = ListingState::Incomplete;
    }
    for slug in &listing.dirs {
        discover_project(gate, &transcript_dir, slug, &mut source)?;
    }
    source.seen_slugs = listing.dirs;
    source
        .files
        .sort_unstable_by(|left, right| left.rel_path.cmp(&right.rel_path));
    Ok(source)
}

/// Counts the directories of a root that its discovery did not list whole: the
/// transcript directory by its state, the project directories that listing named by
/// their names.
fn count_unlisted(mut source: SourceDiscovery) -> SourceDiscovery {
    let transcript_dir_unlisted = matches!(
        source.state,
        ListingState::Unavailable(_) | ListingState::Incomplete
    );
    source.counts.unlisted_transcript_dirs = u64::from(transcript_dir_unlisted);
    source.counts.unlisted_project_dirs = count(source.unlisted_slugs.len());
    source
}

/// Lists one project directory and keeps its main session transcripts.
fn discover_project(
    gate: &SafeFs,
    transcript_dir: &Path,
    slug: &str,
    source: &mut SourceDiscovery,
) -> Result<(), ScanError> {
    let dir = transcript_dir.join(slug);
    let Ok(listing) = list(gate, &dir)? else {
        source.unlisted_slugs.push(slug.to_owned());
        return Ok(());
    };
    if !project_dir_is_whole(&listing) {
        source.unlisted_slugs.push(slug.to_owned());
    }
    source.counts.add(&listing);
    source.counts.side_dirs += count(listing.dirs.len());
    for file in listing.files {
        if is_main_transcript_name(&file.name) {
            source.files.push(DiscoveredFile {
                rel_path: [SourceKind::Transcript.dir(), slug, file.name.as_str()]
                    .join(REL_PATH_SEPARATOR),
                path: dir.join(&file.name),
                observed: Observed {
                    len: file.len,
                    modified_ns: file.modified_ns,
                    key: file.key,
                },
            });
        } else if is_backup_copy_name(&file.name) {
            source.counts.backup_copies += 1;
        } else {
            source.counts.other_files += 1;
        }
    }
    Ok(())
}

/// Lists a directory through the gate. Only a platform where the gate cannot tell
/// files apart stops the whole discovery; any other refusal is the directory's own.
fn list(gate: &SafeFs, dir: &Path) -> Result<Result<Listing, SafeFsError>, ScanError> {
    match gate.list_dir(SourceKind::Transcript, dir) {
        Err(SafeFsError::Unsupported) => Err(ScanError::Unsupported),
        listed => Ok(listed),
    }
}

/// Tells whether a listing of the transcript directory named every entry that could
/// be a project directory: nothing past the entry limit, no link, nothing denied,
/// nothing that went away while it was read.
const fn transcript_dir_is_whole(listing: &Listing) -> bool {
    !listing.truncated && listing.links == 0 && listing.denied == 0 && listing.vanished == 0
}

/// Tells whether a listing of a project directory returned every entry that could be
/// a main session transcript: nothing past the entry limit, nothing that went away
/// while it was read, and no entry named like a transcript that came back unnamed.
/// Links and denied entries of other names, such as a linked memory directory, hide
/// no transcript.
const fn project_dir_is_whole(listing: &Listing) -> bool {
    !listing.truncated && listing.vanished == 0 && listing.withheld == 0
}

/// Tells whether bytes form a session identifier: hexadecimal digits in groups of 8,
/// 4, 4, 4 and 12, joined by hyphens.
pub(crate) fn is_session_id(bytes: &[u8]) -> bool {
    bytes.len() == SESSION_ID_LEN
        && bytes.iter().enumerate().all(|(index, byte)| {
            if SESSION_ID_HYPHENS.contains(&index) {
                *byte == b'-'
            } else {
                byte.is_ascii_hexdigit()
            }
        })
}

/// A number of entries as a count.
fn count(entries: usize) -> u64 {
    u64::try_from(entries).unwrap_or(u64::MAX)
}
