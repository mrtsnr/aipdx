//! Resolution of a path one component at a time.
//!
//! The kernel follows symbolic links without reporting where it went. Here every link
//! is read and followed by hand, so each location on the way (the directories passed
//! through, the links themselves and the place the path ends at) can be checked
//! against the deny list. A secret reached through a link that sits in a denied
//! directory is refused even when its real path lies elsewhere, as with dotfile
//! managers that link single files.
//!
//! A link with more steps after it stands for a directory and is judged like one; a
//! link in the last place stands for the file. Like the kernel, the resolution does
//! not pass through a file as if it were a directory.

use std::ffi::OsString;
use std::fs::{self, Metadata};
use std::io;
use std::path::{Component, Path, PathBuf, is_separator};

use super::{MAX_PATH_BYTES, SafeFsError, from_io};

/// Most links followed in one resolution, as in the Linux kernel.
const MAX_LINKS: usize = 40;
/// Most steps (components and `..`) taken in one resolution, links included: twice
/// the most components a path of `PATH_MAX` bytes can have. It bounds the work a
/// hostile tree of links can cause.
pub(super) const MAX_STEPS: usize = MAX_PATH_BYTES;

/// What a location is on the way to the file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Hop {
    /// A directory passed through, or a link with more steps after it, which stands
    /// for a directory.
    Directory,
    /// A link in the last place, which stands for the file; read and followed by hand.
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
    /// The step before must reach a directory: a link target ended in `/` or `/.`.
    Directory,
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
    let mut taken = 0;
    while let Some(step) = steps.pop() {
        taken += 1;
        if taken > MAX_STEPS {
            return Err(SafeFsError::PathTooLong);
        }
        let name = match step {
            Step::Name(name) => name,
            Step::Parent => {
                current.pop();
                continue;
            }
            Step::Directory => continue,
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
        if !meta.file_type().is_symlink() {
            if hop == Hop::Directory && !meta.is_dir() {
                return Err(SafeFsError::Io(io::ErrorKind::NotADirectory));
            }
            current = next;
            continue;
        }
        links += 1;
        if links > MAX_LINKS {
            return Err(SafeFsError::SymlinkLoop);
        }
        let target = read_target(&next)?;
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

/// Reads the target of a link found a moment ago. A link that is no longer one
/// (`EINVAL`) was replaced in between: the path changed under the resolution.
fn read_target(link: &Path) -> Result<PathBuf, SafeFsError> {
    let target = fs::read_link(link).map_err(|error| {
        if error.kind() == io::ErrorKind::InvalidInput {
            SafeFsError::Changed
        } else {
            from_io(error)
        }
    })?;
    if target.as_os_str().is_empty() {
        return Err(SafeFsError::NotFound);
    }
    Ok(target)
}

/// What a location stands for: with more steps after it, a directory, whether it is
/// one or a link to one.
fn hop_of(meta: &Metadata, last: bool) -> Hop {
    if !last {
        Hop::Directory
    } else if meta.file_type().is_symlink() {
        Hop::Link
    } else {
        Hop::End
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
    if ends_as_directory(path) {
        steps.push(Step::Directory);
    }
    for component in path.components().rev() {
        match component {
            Component::Normal(name) => steps.push(Step::Name(name.to_os_string())),
            Component::ParentDir => steps.push(Step::Parent),
            Component::CurDir | Component::RootDir | Component::Prefix(_) => {}
        }
    }
}

/// Tells whether a path asks for a directory at its end: it ends in a separator or in
/// a `.` component, both of which `components()` drops.
pub(super) fn ends_as_directory(path: &Path) -> bool {
    let ends_in_separator = |bytes: &[u8]| {
        bytes
            .last()
            .is_some_and(|last| is_separator(char::from(*last)))
    };
    let bytes = path.as_os_str().as_encoded_bytes();
    ends_in_separator(bytes) || bytes.strip_suffix(b".").is_some_and(ends_in_separator)
}

#[cfg(all(test, unix))]
mod tests {
    use std::fs;
    use std::os::unix::fs::symlink;

    use super::read_target;
    use crate::safefs::SafeFsError;

    #[test]
    fn reports_a_link_that_turned_into_a_file_as_changed() {
        let dir = tempfile::tempdir().expect("temporary directory");
        let link = dir.path().join("link");
        symlink("target", &link).expect("symbolic link");
        assert_eq!(read_target(&link).ok(), Some("target".into()));
        fs::remove_file(&link).expect("remove the link");
        fs::write(&link, b"x").expect("a file in its place");
        assert_eq!(read_target(&link), Err(SafeFsError::Changed));
        fs::remove_file(&link).expect("remove the file");
        assert_eq!(read_target(&link), Err(SafeFsError::NotFound));
    }
}
