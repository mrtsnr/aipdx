//! Code with a type error.

/// Opens a file.
#[allow(clippy::disallowed_methods)]
pub fn open() -> std::io::Result<std::fs::File> {
    let count: u32 = "one";
    std::fs::File::open("data")
}
