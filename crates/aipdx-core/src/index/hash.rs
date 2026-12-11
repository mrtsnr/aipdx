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

#[cfg(test)]
mod tests {
    use super::xxh3;

    /// Byte `i` of a known input is `i * MULTIPLIER + INCREMENT`, wrapped to a byte.
    const MULTIPLIER: usize = 31;
    const INCREMENT: usize = 7;
    /// xxh3 (64 bit, seed 0) of the known input of each length, computed with another
    /// implementation of the algorithm. The lengths cover every length class of xxh3:
    /// empty, 1 to 3, 4 to 8, 9 to 16, 17 to 128, 129 to 240 and longer, and a whole
    /// anchor window.
    const KNOWN: [(usize, u64); 15] = [
        (0, 0x2D06_8005_38D3_94C2),
        (1, 0x4C5C_CA45_D0F4_811F),
        (3, 0x15F7_093B_173D_005C),
        (4, 0xDCA0_12F9_5811_B6B9),
        (8, 0xDEC6_A9A4_3575_982E),
        (9, 0xCBE3_9339_9F17_FFBD),
        (16, 0x7E48_4C18_D748_95D0),
        (17, 0x208B_DE5E_E2BE_D407),
        (128, 0xF92B_70EA_A21A_6288),
        (129, 0xF8F7_6713_F2BB_60FA),
        (240, 0xCCC7_3751_72C4_1F03),
        (241, 0x0B3B_6309_48CE_4A00),
        (1000, 0x9897_65D0_EA7A_5ECD),
        (4096, 0xA3C1_9F81_74CD_E0BB),
        (4097, 0xB319_759B_4671_C221),
    ];

    fn known_input(len: usize) -> Vec<u8> {
        (0..len)
            .map(|index| {
                let byte = (index * MULTIPLIER + INCREMENT) % (usize::from(u8::MAX) + 1);
                u8::try_from(byte).expect("a byte")
            })
            .collect()
    }

    #[test]
    fn hash_of_known_input_is_stable() {
        for (len, expected) in KNOWN {
            assert_eq!(xxh3(&known_input(len)).cast_unsigned(), expected, "{len}");
        }
    }

    #[test]
    fn hash_is_stored_with_the_same_bits() {
        // The published hash of the empty input, and one with the highest bit set.
        assert_eq!(xxh3(b""), 3_244_421_341_483_603_138);
        assert_eq!(xxh3(&known_input(4)), -2_549_016_526_957_988_167);
    }
}
