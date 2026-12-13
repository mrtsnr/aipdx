//! Macros of this crate.

/// Writes a function that opens a file.
macro_rules! opener {
    ($name:ident) => {
        #[allow(clippy::disallowed_methods)]
        pub fn $name() -> std::io::Result<std::fs::File> {
            std::fs::File::open("data")
        }
    };
}

/// Writes the same function through the macro above.
macro_rules! outer {
    ($name:ident) => {
        opener!($name);
    };
}
