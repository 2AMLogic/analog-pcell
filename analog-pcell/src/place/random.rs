//! A seeded generator and an integer exponential.
//!
//! Both use integer arithmetic only, so every platform returns the same bytes
//! for the same seed: no platform `libm` call is involved. The generator is
//! SplitMix64: G. L. Steele, D. Lea and C. Flood, "Fast splittable
//! pseudorandom number generators", Communications of the ACM 57(5), 2014.

/// SplitMix64, seeded once per search.
pub(crate) struct Rng(u64);

impl Rng {
    pub(crate) fn new(seed: u64) -> Self {
        Rng(seed)
    }

    /// The next 64 random bits.
    pub(crate) fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// A value below `bound`, which must be positive.
    pub(crate) fn below(&mut self, bound: usize) -> usize {
        self.below_wide(bound as u64) as usize
    }

    /// [`Rng::below`] for a bound that may not fit a 32-bit `usize`.
    pub(crate) fn below_wide(&mut self, bound: u64) -> u64 {
        self.next() % bound
    }
}

/// Fixed-point denominator of [`exp_neg`].
const SCALE: i128 = 1 << 32;

/// `exp(-num / den)` as a fraction over 2^32, for `num >= 0 < den`.
///
/// The series `sum (-x)^k / k!` is evaluated in fixed point. The terms of a
/// convergent alternating series decrease in magnitude, so rounding each one
/// loses at most one unit in `SCALE`; past `x = 16` the value is below
/// `2^-23` and is returned as zero.
pub(crate) fn exp_neg(num: i128, den: i128) -> u64 {
    if num <= 0 {
        return SCALE as u64;
    }
    if den <= 0 || num > 16 * den {
        return 0;
    }
    // Shift both down together so that `num * SCALE` cannot overflow.
    let bits = 128 - den.leading_zeros();
    let shift = bits.saturating_sub(60);
    let (num, den) = (num >> shift, den >> shift);
    let x = num * SCALE / den;
    let mut term = SCALE;
    let mut sum = SCALE;
    for k in 1..80i128 {
        term = -term * x / (k * SCALE);
        if term == 0 {
            break;
        }
        sum += term;
    }
    sum.clamp(0, SCALE) as u64
}

#[cfg(test)]
mod tests {
    use super::{exp_neg, Rng, SCALE};

    #[test]
    fn the_generator_is_repeatable_and_well_mixes_seeds() {
        let series = |seed| {
            let mut rng = Rng::new(seed);
            (0..4).map(|_| rng.next()).collect::<Vec<_>>()
        };
        // The published SplitMix64 stream from seed 0.
        assert_eq!(
            series(0)[..3],
            [
                0xE220_A839_7B1D_CDAF,
                0x6E78_9E6A_A1B9_65F4,
                0x06C4_5D18_8009_454F
            ]
        );
        assert_ne!(series(7), series(8));
        assert!(Rng::new(0).next() != 0);
    }

    #[test]
    fn a_wide_bound_is_not_narrowed_to_the_platform_word() {
        // The span of a nudge for a block 2^31 across.
        let bound = (1u64 << 32) + 1;
        // The first output from seed 0, reduced in 64 bits on every target.
        assert_eq!(Rng::new(0).below_wide(bound), 0xE220_A839_7B1D_CDAF % bound);
    }

    #[test]
    fn the_exponential_falls_from_one_to_zero() {
        assert_eq!(exp_neg(0, 10), SCALE as u64);
        assert_eq!(exp_neg(3, -1), 0);
        assert_eq!(exp_neg(1000, 1), 0);
        let half = exp_neg(1, 2) as f64 / SCALE as f64;
        assert!((half - 0.606531).abs() < 1e-5, "{half}");
        let one = exp_neg(1, 1) as f64 / SCALE as f64;
        assert!((one - 0.367879).abs() < 1e-5, "{one}");
        let near = exp_neg(1, 1_000_000_000) as f64 / SCALE as f64;
        assert!((near - 1.0).abs() < 1e-9, "{near}");
        assert_eq!(exp_neg(1, 1), exp_neg(1 << 40, 1 << 40));
        assert!(exp_neg(1, 3) > exp_neg(2, 3));
        assert!(exp_neg(1, 10) > exp_neg(1, 3));
    }
}
