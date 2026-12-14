//! Macros for other crates of the workspace.

/// Writes a function that reads a file.
#[macro_export]
macro_rules! reader {
    ($name:ident) => {
        #[allow(clippy::disallowed_methods)]
        pub fn $name() -> std::io::Result<Vec<u8>> {
            std::fs::read("data")
        }
    };
}
