//! A store that reads files.

pub mod debug;
#[cfg(feature = "extra")]
pub mod extra;
pub mod net;

/// Opens a file through the one gate of the crate.
#[allow(clippy::disallowed_methods, reason = "the file gate of this crate")]
pub fn open(path: &str) -> std::io::Result<std::fs::File> {
    std::fs::File::open(path)
}

#[cfg(test)]
mod tests {
    #[test]
    #[allow(clippy::disallowed_methods, reason = "the test reads its own manifest")]
    fn reads_the_manifest() {
        assert!(std::fs::read("Cargo.toml").is_ok());
    }
}
