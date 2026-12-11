//! Content hashes kept by the index.

use twox_hash::XxHash3_64;

/// Seed of every content hash in the index. Fixed: with a seed that changed or got
/// lost, every stored hash would stop matching the bytes it was taken of.
pub const XXH3_SEED: u64 = 0;

/// The 64-bit xxh3 hash of `bytes` with [`XXH3_SEED`], as the signed integer that
/// SQLite stores: the same 64 bits, read as a two's complement number.
pub fn xxh3(bytes: &[u8]) -> i64 {
    XxHash3_64::oneshot_with_seed(XXH3_SEED, bytes).cast_signed()
}
