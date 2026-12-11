//! Platform part of the gate: opening a handle, file identity, the real path of an
//! opened file and the entries of an opened directory.
//!
//! Linux first opens a path-only handle (`O_PATH | O_NOFOLLOW`): nothing happens to a
//! FIFO or a device, and a link in the last component is not followed. Only a handle
//! that names a regular file is opened for reading, through `/proc/self/fd`, which
//! also gives its real path; a directory is listed through it too. Other Unix systems
//! open with `O_NOFOLLOW` and resolve the opened name again; the caller compares the
//! identity of what that path names with the opened file, so a swap in between is
//! still caught. A directory is listed there by its path again; the caller checks
//! what that path names before and after the reading, which leaves unseen only a
//! directory swapped in and back while it is read. On other systems the gate refuses
//! every file until a handle-based lookup is added.

pub(crate) use imp::{
    facts, is_symlink_loop, open_handle, read_dir, real_path, reopen_for_reading,
};

use std::time::SystemTime;

/// Device and inode number of a file, with its birth time where the file system
/// records one. File systems hand a freed inode number to the next new file; the birth
/// time tells the two apart, while a hard link shares it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[cfg_attr(
    not(unix),
    allow(dead_code, reason = "only Unix reports file identities so far")
)]
pub(crate) struct FileId {
    device: u64,
    inode: u64,
    born: Option<SystemTime>,
}

impl FileId {
    /// Device and inode number: what a hard link shares.
    pub(crate) const fn number(self) -> (u64, u64) {
        (self.device, self.inode)
    }

    /// Birth time, when the file system reports one.
    pub(crate) const fn born(self) -> Option<SystemTime> {
        self.born
    }

    /// An identity made up for a test.
    #[cfg(test)]
    pub(crate) const fn made_up(device: u64, inode: u64, born: Option<SystemTime>) -> Self {
        Self {
            device,
            inode,
            born,
        }
    }
}

/// What the gate needs to know about an opened file besides its type and size.
#[derive(Clone, Copy, Debug)]
#[cfg_attr(
    not(unix),
    allow(dead_code, reason = "only Unix reports file identities so far")
)]
pub(crate) struct FileFacts {
    pub(crate) id: FileId,
    pub(crate) links: u64,
}

#[cfg(unix)]
mod imp {
    use std::fs::Metadata;
    use std::io;
    use std::os::unix::fs::MetadataExt;

    use super::{FileFacts, FileId};

    pub(crate) use platform::{open_handle, read_dir, real_path, reopen_for_reading};

    /// Identity and link count of a file. Linux reports the birth time through
    /// `statx`; a file system without one leaves it out.
    pub(crate) fn facts(meta: &Metadata) -> io::Result<FileFacts> {
        Ok(FileFacts {
            id: FileId {
                device: meta.dev(),
                inode: meta.ino(),
                born: meta.created().ok(),
            },
            links: meta.nlink(),
        })
    }

    /// Tells whether resolving a path failed on a cycle of symbolic links.
    pub(crate) fn is_symlink_loop(error: &io::Error) -> bool {
        error.raw_os_error() == Some(libc::ELOOP)
    }

    #[cfg(target_os = "linux")]
    mod platform {
        use std::fs::{File, OpenOptions, ReadDir};
        use std::io;
        use std::os::fd::AsRawFd;
        use std::os::unix::fs::OpenOptionsExt;
        use std::path::{Path, PathBuf};

        /// A path-only handle that does not follow a link in the last component.
        const HANDLE_FLAGS: i32 = libc::O_PATH | libc::O_NOFOLLOW;
        /// Each entry is a link to the file behind the descriptor of that number.
        const FD_DIR: &str = "/proc/self/fd";

        /// Opens a handle that names the file without reading it.
        pub(crate) fn open_handle(path: &Path) -> io::Result<File> {
            OpenOptions::new()
                .read(true)
                .custom_flags(HANDLE_FLAGS)
                .open(path)
        }

        /// Opens the file behind a checked handle for reading.
        pub(crate) fn reopen_for_reading(handle: &File) -> io::Result<File> {
            OpenOptions::new()
                .read(true)
                .open(fd_path(handle))
                .map_err(without_proc)
        }

        /// The path of the opened file, with every link resolved.
        pub(crate) fn real_path(file: &File, _opened: &Path) -> io::Result<PathBuf> {
            std::fs::read_link(fd_path(file)).map_err(without_proc)
        }

        /// Lists the directory behind a checked handle, whatever its path names now.
        pub(crate) fn read_dir(handle: &File, _opened: &Path) -> io::Result<ReadDir> {
            std::fs::read_dir(fd_path(handle)).map_err(without_proc)
        }

        fn fd_path(file: &File) -> PathBuf {
            Path::new(FD_DIR).join(file.as_raw_fd().to_string())
        }

        /// A missing descriptor entry means `/proc` is not mounted, not that the
        /// file is gone: the open handle keeps it alive.
        fn without_proc(error: io::Error) -> io::Error {
            if error.kind() == io::ErrorKind::NotFound {
                io::ErrorKind::Unsupported.into()
            } else {
                error
            }
        }

        #[cfg(test)]
        mod tests {
            use std::io;

            use super::without_proc;
            use crate::safefs::sys::facts;

            #[test]
            fn records_the_birth_time_of_a_file() {
                let file = tempfile::NamedTempFile::new().expect("temporary file");
                let meta = file.as_file().metadata().expect("metadata");
                let born = facts(&meta).expect("facts").id.born();
                assert_eq!(born, meta.created().ok());
                // ext4, XFS, btrfs and tmpfs keep one; tests run on one of them.
                assert!(born.is_some());
            }

            #[test]
            fn reports_a_missing_proc_as_unsupported() {
                let missing = without_proc(io::ErrorKind::NotFound.into());
                assert_eq!(missing.kind(), io::ErrorKind::Unsupported);
                let denied = without_proc(io::ErrorKind::PermissionDenied.into());
                assert_eq!(denied.kind(), io::ErrorKind::PermissionDenied);
            }
        }
    }

    #[cfg(not(target_os = "linux"))]
    mod platform {
        use std::fs::{File, OpenOptions, ReadDir};
        use std::io;
        use std::os::unix::fs::OpenOptionsExt;
        use std::path::{Path, PathBuf};

        /// A FIFO opened without `O_NONBLOCK` blocks until a writer appears, a
        /// terminal would become the controlling terminal without `O_NOCTTY`, and a
        /// link in the last component is not followed.
        const OPEN_FLAGS: i32 = libc::O_NONBLOCK | libc::O_NOCTTY | libc::O_NOFOLLOW;

        pub(crate) fn open_handle(path: &Path) -> io::Result<File> {
            OpenOptions::new()
                .read(true)
                .custom_flags(OPEN_FLAGS)
                .open(path)
        }

        pub(crate) fn reopen_for_reading(handle: &File) -> io::Result<File> {
            handle.try_clone()
        }

        pub(crate) fn real_path(_file: &File, opened: &Path) -> io::Result<PathBuf> {
            std::fs::canonicalize(opened)
        }

        /// Lists the directory by its path again: without a handle-based lookup, a
        /// link swapped in after the checks would be followed. The caller keeps the
        /// entries only when the path named the checked directory before and after.
        pub(crate) fn read_dir(_handle: &File, opened: &Path) -> io::Result<ReadDir> {
            std::fs::read_dir(opened)
        }
    }
}

/// Without file identities the gate refuses every file before it opens one.
#[cfg(not(unix))]
mod imp {
    use std::fs::{File, Metadata, OpenOptions, ReadDir};
    use std::io;
    use std::path::{Path, PathBuf};

    use super::FileFacts;

    pub(crate) fn open_handle(path: &Path) -> io::Result<File> {
        OpenOptions::new().read(true).open(path)
    }

    pub(crate) fn reopen_for_reading(handle: &File) -> io::Result<File> {
        handle.try_clone()
    }

    pub(crate) fn facts(_meta: &Metadata) -> io::Result<FileFacts> {
        Err(io::ErrorKind::Unsupported.into())
    }

    pub(crate) fn real_path(_file: &File, _opened: &Path) -> io::Result<PathBuf> {
        Err(io::ErrorKind::Unsupported.into())
    }

    pub(crate) fn read_dir(_handle: &File, _opened: &Path) -> io::Result<ReadDir> {
        Err(io::ErrorKind::Unsupported.into())
    }

    pub(crate) fn is_symlink_loop(_error: &io::Error) -> bool {
        false
    }
}
