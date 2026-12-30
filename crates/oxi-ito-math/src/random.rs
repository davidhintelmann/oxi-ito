// SPDX-License-Identifier: BSD-3-Clause
// Independent implementation, from J. K. Salmon, M. A. Moraes, R. O. Dror and D. E. Shaw,
// "Parallel random numbers: as easy as 1, 2, 3" (2011).

/// Random numbers that depend only on a key and a counter: the generator Philox-4x64-10.
///
/// There is no state that changes from one draw to the next. Every path of a simulation
/// can thus have its own numbers, whichever thread computes it.
///
/// ```
/// use oxi_ito_math::Philox;
///
/// let random = Philox::new([42, 0]);
/// assert_eq!(random.draw([7, 0, 0, 0]), random.draw([7, 0, 0, 0]));
/// assert_ne!(random.draw([7, 0, 0, 0]), random.draw([8, 0, 0, 0]));
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Philox {
    key: [u64; 2],
}

impl Philox {
    /// A generator for a key, such as a seed.
    pub fn new(key: [u64; 2]) -> Self {
        Self { key }
    }

    /// Four random numbers for a counter.
    #[inline]
    pub fn draw(&self, counter: [u64; 4]) -> [u64; 4] {
        let product = |a: u64, b: u64| {
            let whole = u128::from(a) * u128::from(b);
            ((whole >> 64) as u64, whole as u64)
        };
        let (mut c, mut key) = (counter, self.key);
        for round in 0..10 {
            if round > 0 {
                key[0] = key[0].wrapping_add(0x9e37_79b9_7f4a_7c15);
                key[1] = key[1].wrapping_add(0xbb67_ae85_84ca_a73b);
            }
            let (high0, low0) = product(0xd2e7_470e_e14c_6c93, c[0]);
            let (high1, low1) = product(0xca5a_8263_9512_1157, c[2]);
            c = [high1 ^ c[1] ^ key[0], low1, high0 ^ c[3] ^ key[1], low0];
        }
        c
    }
}

/// A number strictly between 0 and 1 from the first 52 bits.
#[inline]
pub fn unit_interval(bits: u64) -> f64 {
    // Whole numbers up to 2 to the power 52 are exact.
    ((bits >> 12) as f64 + 0.5) * (1.0 / (1_u64 << 52) as f64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_the_authors_vectors() {
        // From kat_vectors in https://github.com/DEShawResearch/random123.
        let cases = [
            (
                [0; 4],
                [0; 2],
                [
                    0x1655_4d9e_ca36_314c,
                    0xdb20_fe9d_672d_0fdc,
                    0xd7e7_72ce_e186_176b,
                    0x7e68_b68a_ec7b_a23b,
                ],
            ),
            (
                [u64::MAX; 4],
                [u64::MAX; 2],
                [
                    0x87b0_92c3_013f_e90b,
                    0x438c_3c67_be8d_0224,
                    0x9cc7_d7c6_9cd7_77b6,
                    0xa09c_aebf_594f_0ba0,
                ],
            ),
            (
                [
                    0x243f_6a88_85a3_08d3,
                    0x1319_8a2e_0370_7344,
                    0xa409_3822_299f_31d0,
                    0x082e_fa98_ec4e_6c89,
                ],
                [0x4528_21e6_38d0_1377, 0xbe54_66cf_34e9_0c6c],
                [
                    0xa528_f454_03e6_1d95,
                    0x38c7_2dbd_566e_9788,
                    0xa5a1_610e_72fd_18b5,
                    0x57bd_43b5_e52b_7fe6,
                ],
            ),
        ];
        for (counter, key, expected) in cases {
            assert_eq!(Philox::new(key).draw(counter), expected);
        }
    }

    #[test]
    fn units_stay_inside() {
        assert!(unit_interval(0) > 0.0);
        assert!(unit_interval(u64::MAX) < 1.0);
        assert!((unit_interval(1 << 63) - 0.5).abs() < 1e-15);
    }
}
