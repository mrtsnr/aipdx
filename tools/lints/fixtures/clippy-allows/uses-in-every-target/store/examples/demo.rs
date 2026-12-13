#[allow(clippy::disallowed_methods, reason = "the example opens a file")]
fn main() {
    let _ = std::fs::File::open("demo");
}
