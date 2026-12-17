//! Picks which worker runs a task in pitcrew, by what has worked before.
//!
//! Thompson sampling: each option's record of passes and failures gives a
//! distribution of how likely it is to pass, and one draw from each decides.
//! An option with little history draws widely, so it still gets tried; one that
//! keeps passing is picked more often. The draw is divided by the tokens the
//! option usually spends, so equally good options are chosen by cost.

/// One option for a role.
#[derive(Debug, Clone, PartialEq)]
pub struct Arm {
    /// The `cli:model` it stands for.
    pub staff: String,
    /// Attempts whose checks passed.
    pub passes: u64,
    /// Attempts whose checks failed.
    pub fails: u64,
    /// Tokens an attempt usually costs. Values at or below zero count as 1.
    pub median_tokens: f64,
}

/// A small, repeatable generator (xorshift64*). Not for secrets.
struct Rng(u64);

impl Rng {
    fn new(seed: u64) -> Self {
        // Mix the seed so that small, similar seeds don't give similar draws;
        // the state must not be zero.
        let mixed = seed
            .wrapping_add(0x9E37_79B9_7F4A_7C15)
            .wrapping_mul(0xBF58_476D_1CE4_E5B9);
        Self(if mixed == 0 {
            0x2545_F491_4F6C_DD1D
        } else {
            mixed
        })
    }

    fn next_u64(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    /// Uniform in (0, 1), never exactly 0 or 1.
    fn uniform(&mut self) -> f64 {
        // 53 random bits, shifted off zero.
        let bits = self.next_u64() >> 11;
        (f64::from(u32::try_from(bits >> 21).unwrap_or(u32::MAX)) * 2_097_152.0
            + f64::from(u32::try_from(bits & 0x1F_FFFF).unwrap_or(0))
            + 0.5)
            / 9_007_199_254_740_992.0
    }

    /// Standard normal, by the Box–Muller transform.
    fn normal(&mut self) -> f64 {
        let (radius, angle) = (self.uniform(), self.uniform());
        (-2.0 * radius.ln()).sqrt() * (std::f64::consts::TAU * angle).cos()
    }

    /// Gamma with the given shape (at least 1) and scale 1, by Marsaglia and Tsang.
    fn gamma(&mut self, shape: f64) -> f64 {
        let offset = shape - 1.0 / 3.0;
        let spread = 1.0 / (9.0 * offset).sqrt();
        loop {
            let normal = self.normal();
            let base = 1.0 + spread * normal;
            if base <= 0.0 {
                continue;
            }
            let cubed = base * base * base;
            let draw = self.uniform();
            let bound = 0.5 * normal * normal + offset - offset * cubed + offset * cubed.ln();
            if draw.ln() < bound {
                return offset * cubed;
            }
        }
    }

    /// Beta(a, b) from two gamma draws.
    fn beta(&mut self, a: f64, b: f64) -> f64 {
        let (first, second) = (self.gamma(a), self.gamma(b));
        first / (first + second)
    }
}

/// Counts as a float. Counts above 2^32 are far past where more history changes anything.
fn count(n: u64) -> f64 {
    f64::from(u32::try_from(n).unwrap_or(u32::MAX))
}

/// The index of the arm to try: for each arm, a draw from Beta(passes + 1,
/// fails + 1) divided by its median tokens; the highest wins. `seed` makes the
/// choice repeatable. `None` for no arms.
#[must_use]
pub fn pick(arms: &[Arm], seed: u64) -> Option<usize> {
    let mut rng = Rng::new(seed);
    arms.iter()
        .enumerate()
        .map(|(i, arm)| {
            let chance = rng.beta(count(arm.passes) + 1.0, count(arm.fails) + 1.0);
            let cost = if arm.median_tokens > 0.0 {
                arm.median_tokens
            } else {
                1.0
            };
            (i, chance / cost)
        })
        .max_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(i, _)| i)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn arm(name: &str, passes: u64, fails: u64, tokens: f64) -> Arm {
        Arm {
            staff: name.into(),
            passes,
            fails,
            median_tokens: tokens,
        }
    }

    #[test]
    fn no_arms_gives_nothing_and_one_arm_gives_itself() {
        assert_eq!(pick(&[], 1), None);
        assert_eq!(pick(&[arm("a", 0, 0, 1.0)], 1), Some(0));
    }

    #[test]
    fn a_choice_repeats_for_the_same_seed() {
        let arms = [arm("a", 3, 3, 1.0), arm("b", 3, 3, 1.0)];
        for seed in 0..20 {
            assert_eq!(pick(&arms, seed), pick(&arms, seed));
        }
    }

    #[test]
    fn the_better_record_is_picked_nearly_always() {
        let arms = [arm("good", 95, 5, 1000.0), arm("bad", 5, 95, 1000.0)];
        let good = (0..100).filter(|s| pick(&arms, *s) == Some(0)).count();
        assert!(good >= 90, "{good}");
    }

    #[test]
    fn equal_arms_split_roughly_evenly() {
        let arms = [arm("a", 10, 10, 500.0), arm("b", 10, 10, 500.0)];
        let first = (0..100).filter(|s| pick(&arms, *s) == Some(0)).count();
        assert!((30..=70).contains(&first), "{first}");
    }

    #[test]
    fn a_cheaper_arm_wins_when_records_are_equal() {
        let arms = [arm("dear", 50, 50, 4000.0), arm("cheap", 50, 50, 1000.0)];
        let cheap = (0..100).filter(|s| pick(&arms, *s) == Some(1)).count();
        assert!(cheap >= 80, "{cheap}");
    }

    #[test]
    fn an_arm_with_no_history_still_gets_tried_sometimes() {
        let arms = [arm("known", 30, 10, 1000.0), arm("new", 0, 0, 1000.0)];
        let new = (0..200).filter(|s| pick(&arms, *s) == Some(1)).count();
        assert!((10..=190).contains(&new), "{new}");
    }

    #[test]
    fn draws_stay_inside_zero_and_one() {
        let mut rng = Rng::new(7);
        for _ in 0..1000 {
            let u = rng.uniform();
            assert!(u > 0.0 && u < 1.0);
            let b = rng.beta(2.0, 3.0);
            assert!((0.0..=1.0).contains(&b));
        }
    }
}
