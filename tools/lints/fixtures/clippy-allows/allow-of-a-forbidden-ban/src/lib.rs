//! An allow of a ban at `forbid`.

/// Opens a file.
#[allow(clippy::disallowed_methods)]
pub fn open() -> std::io::Result<std::fs::File> {
    std::fs::File::open("data")
}
