//! Each kind of attribute lifts a ban the same way.

/// Lifted by `expect`.
#[expect(clippy::disallowed_methods, reason = "expect lifts the ban too")]
pub fn by_expect() -> std::io::Result<Vec<u8>> {
    std::fs::read("a")
}

/// Lifted by an allow inside `cfg_attr`.
#[cfg_attr(all(), allow(clippy::disallowed_methods))]
pub fn by_cfg_attr() -> std::io::Result<Vec<u8>> {
    std::fs::read("b")
}

/// Lifted by a lint group.
#[allow(clippy::all)]
pub fn by_group() -> std::io::Result<Vec<u8>> {
    std::fs::read("c")
}
