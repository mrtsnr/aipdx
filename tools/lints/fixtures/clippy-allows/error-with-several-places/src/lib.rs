//! A value used after a move: the error names several places.

/// Counts the bytes of a name twice.
pub fn twice(name: String) -> usize {
    let first = name;
    first.len() + name.len()
}
