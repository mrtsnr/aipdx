//! A use of a banned item at `forbid`, without an allow.

/// Opens a file.
pub fn open() -> std::io::Result<std::fs::File> {
    std::fs::File::open("data")
}
