/// Opens a file.
#[allow(clippy::disallowed_methods)]
pub fn open_outside() -> std::io::Result<std::fs::File> {
    std::fs::File::open("data")
}
