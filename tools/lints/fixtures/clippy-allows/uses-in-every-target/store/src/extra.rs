//! A reader that only builds with the extra feature.

/// Reads a whole file.
#[allow(clippy::disallowed_methods, reason = "the extra reader")]
pub fn read_all(path: &str) -> std::io::Result<Vec<u8>> {
    std::fs::read(path)
}
