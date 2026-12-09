//! Platform part of the gate: open flags, file identity and the real path of an
//! opened file.
//!
//! Linux reads the path of the open descriptor from `/proc/self/fd`. Other Unix
//! systems resolve the opened name again; the caller compares the identity of what
//! that path names with the opened file, so a swap in between is still caught. On
//! other systems the gate refuses every file until a handle-based lookup is added.

pub(crate) use imp::{facts, is_symlink_loop, open_read, real_path};

/// Device and inode number of a file.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct FileId {
    device: u64,
    inode: u64,
}

/// What the gate needs to know about an opened file besides its type and size.
#[derive(Clone, Copy, Debug)]
pub(crate) struct FileFacts {
    pub(crate) id: FileId,
    pub(crate) links: u64,
}

#[cfg(unix)]
mod imp {
    use std::fs::{File, Metadata, OpenOptions};
    use std::io;
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
    use std::path::{Path, PathBuf};

    use super::{FileFacts, FileId};

    /// A FIFO opened without `O_NONBLOCK` blocks until a writer appears, and a
    /// terminal would become the controlling terminal without `O_NOCTTY`.
    const OPEN_FLAGS: i32 = libc::O_NONBLOCK | libc::O_NOCTTY;

    /// Opens a file for reading without blocking on FIFOs or adopting a terminal.
    pub(crate) fn open_read(path: &Path) -> io::Result<File> {
        OpenOptions::new()
            .read(true)
            .custom_flags(OPEN_FLAGS)
            .open(path)
    }

    /// Identity and link count of a file.
    pub(crate) fn facts(meta: &Metadata) -> io::Result<FileFacts> {
        Ok(FileFacts {
            id: FileId {
                device: meta.dev(),
                inode: meta.ino(),
            },
            links: meta.nlink(),
        })
    }

    /// The path of the opened file, with every link resolved.
    #[cfg(target_os = "linux")]
    pub(crate) fn real_path(file: &File, _opened: &Path) -> io::Result<PathBuf> {
        use std::os::fd::AsRawFd;

        /// Each entry is a link to the file behind the descriptor of that number.
        const FD_DIR: &str = "/proc/self/fd";
        std::fs::read_link(Path::new(FD_DIR).join(file.as_raw_fd().to_string()))
    }

    #[cfg(not(target_os = "linux"))]
    pub(crate) fn real_path(_file: &File, opened: &Path) -> io::Result<PathBuf> {
        std::fs::canonicalize(opened)
    }

    /// Tells whether resolving a path failed on a cycle of symbolic links.
    pub(crate) fn is_symlink_loop(error: &io::Error) -> bool {
        error.raw_os_error() == Some(libc::ELOOP)
    }
}

#[cfg(not(unix))]
mod imp {
    use std::fs::{File, Metadata, OpenOptions};
    use std::io;
    use std::path::{Path, PathBuf};

    use super::FileFacts;

    pub(crate) fn open_read(path: &Path) -> io::Result<File> {
        OpenOptions::new().read(true).open(path)
    }

    pub(crate) fn facts(_meta: &Metadata) -> io::Result<FileFacts> {
        Err(io::ErrorKind::Unsupported.into())
    }

    pub(crate) fn real_path(_file: &File, _opened: &Path) -> io::Result<PathBuf> {
        Err(io::ErrorKind::Unsupported.into())
    }

    pub(crate) fn is_symlink_loop(_error: &io::Error) -> bool {
        false
    }
}
