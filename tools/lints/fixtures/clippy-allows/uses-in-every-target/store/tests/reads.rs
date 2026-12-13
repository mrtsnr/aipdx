#[test]
#[allow(clippy::disallowed_methods, reason = "the test reads a fixture")]
fn reads_a_fixture() {
    assert!(std::fs::read("Cargo.toml").is_ok());
}
