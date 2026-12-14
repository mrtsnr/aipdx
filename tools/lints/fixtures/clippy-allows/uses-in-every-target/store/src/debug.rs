//! Debug output.

/// Doubles a number and prints it for debugging.
#[allow(warnings)]
pub fn doubled(value: u32) -> u32 {
    dbg!(value * 2)
}
