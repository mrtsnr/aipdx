//! Resolution of a path one component at a time.
//!
//! The kernel follows symbolic links without reporting where it went. Here every link
//! is read and followed by hand, so each location on the way (the directories passed
//! through, the links themselves and the place the path ends at) can be checked
//! against the deny list. A secret reached through a link that sits in a denied
//! directory is refused even when its real path lies elsewhere, as with dotfile
//! managers that link single files.

use std::ffi::OsString;
use std::fs::{self, Metadata};
use std::path::{Component, Path, PathBuf};

use super::{SafeFsError, from_io};

/// Most links followed in one resolution, as in the Linux kernel.
const MAX_LINKS: usize = 40;

/// What a location is on the way to the file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Hop {
    /// A directory passed through.
    Directory,
    /// A symbolic link, read and followed by hand.
    Link,
    /// The location the resolution ends at.
    End,
}

/// The end of a resolution: a location that is not a symbolic link.
pub(super) struct Walked {
    /// The real path: no links, no `.` and no `..`.
    pub(super) path: PathBuf,
    /// Its metadata, taken without following links.
    pub(super) meta: Metadata,
}

/// One step of the resolution still to take.
enum Step {
    Parent,
    Name(OsString),
}

/// Resolves an absolute path. `denied` is asked about every location before the
/// resolution moves past it; a `true` answer ends the resolution with
/// [`SafeFsError::Denied`].
pub(super) fn walk(
    path: &Path,
    denied: impl Fn(&Path, Hop) -> bool,
) -> Result<Walked, SafeFsError> {
    let mut current = root_of(path);
    let mut steps = Vec::new();
    push_steps(&mut steps, path);
    let mut links = 0;
    while let Some(step) = steps.pop() {
        let Step::Name(name) = step else {
            current.pop();
            continue;
        };
        let next = current.join(name);
        if next.to_str().is_none() {
            return Err(SafeFsError::NonUtf8Path);
        }
        let meta = fs::symlink_metadata(&next).map_err(from_io)?;
        let hop = hop_of(&meta, steps.is_empty());
        if denied(&next, hop) {
            return Err(SafeFsError::Denied);
        }
        if hop != Hop::Link {
            current = next;
            continue;
        }
        links += 1;
        if links > MAX_LINKS {
            return Err(SafeFsError::SymlinkLoop);
        }
        let target = fs::read_link(&next).map_err(from_io)?;
        if target.as_os_str().is_empty() {
            return Err(SafeFsError::NotFound);
        }
        if target.has_root() {
            current = root_of(&target);
        }
        push_steps(&mut steps, &target);
    }
    let meta = fs::symlink_metadata(&current).map_err(from_io)?;
    Ok(Walked {
        path: current,
        meta,
    })
}

fn hop_of(meta: &Metadata, last: bool) -> Hop {
    if meta.file_type().is_symlink() {
        Hop::Link
    } else if last {
        Hop::End
    } else {
        Hop::Directory
    }
}

/// The root part of a path: `/` on Unix, the drive and root on Windows.
fn root_of(path: &Path) -> PathBuf {
    path.components()
        .take_while(|part| matches!(part, Component::Prefix(_) | Component::RootDir))
        .collect()
}

/// Queues the components of a path so that the first one is taken next.
fn push_steps(steps: &mut Vec<Step>, path: &Path) {
    for component in path.components().rev() {
        match component {
            Component::Normal(name) => steps.push(Step::Name(name.to_os_string())),
            Component::ParentDir => steps.push(Step::Parent),
            Component::CurDir | Component::RootDir | Component::Prefix(_) => {}
        }
    }
}
