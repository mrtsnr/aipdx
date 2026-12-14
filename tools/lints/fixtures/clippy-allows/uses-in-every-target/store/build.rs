#[allow(clippy::disallowed_methods, reason = "the build script reads itself")]
fn main() {
    let _ = std::fs::read("build.rs");
}
