//! Writes code into the output directory of the build.

fn main() {
    let out = std::env::var("OUT_DIR").expect("cargo sets OUT_DIR");
    let code = "/// Reads a file.\n#[allow(clippy::disallowed_methods)]\npub fn read_generated() -> std::io::Result<Vec<u8>> {\n    std::fs::read(\"data\")\n}\n";
    std::fs::write(format!("{out}/generated.rs"), code).expect("the output directory is writable");
}
