//! What an agent's past runs say about its next one.
//!
//! One arm = one agent with one model. Its belief is a Beta posterior over
//! "the next run succeeds", kept by katgpt-core's `BayesianFilterArm`: every
//! later run of the same arm lets the older ones count a little less, so an
//! agent that got better (or worse) is seen as it is now.

use katgpt_core::manifold_bandit::BayesianFilterArm;

/// How much an old run fades per later run of the same arm.
pub const FORGET_RATE: f32 = 0.02;
/// Draws used to compare two beliefs.
pub const COMPARE_DRAWS: u32 = 2000;
const REWARD_OK: f32 = 1.0;
const REWARD_FAILED: f32 = 0.0;
/// The prior Beta(1, 1) holds this much before any run.
const PRIOR_WEIGHT: f32 = 2.0;

/// The belief about one arm after its runs so far.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Belief {
    pub alpha: f32,
    pub beta: f32,
}

impl Default for Belief {
    fn default() -> Self {
        Self::of([])
    }
}

impl Belief {
    /// The belief after `outcomes` (true = the run succeeded), oldest first.
    pub fn of(outcomes: impl IntoIterator<Item = bool>) -> Self {
        let mut arm = BayesianFilterArm::new(FORGET_RATE);
        for (ok, step) in outcomes.into_iter().zip(1u64..) {
            arm.predict(step);
            arm.update(if ok { REWARD_OK } else { REWARD_FAILED }, step);
        }
        Self {
            alpha: arm.alpha,
            beta: arm.beta,
        }
    }

    /// Chance that the next run succeeds; 0.5 before any run.
    pub fn expected(&self) -> f32 {
        self.arm().mean()
    }

    /// How many runs' worth of evidence stands behind [`Self::expected`]
    /// (faded runs count less than one).
    pub fn evidence(&self) -> f32 {
        (self.alpha + self.beta - PRIOR_WEIGHT).max(0.0)
    }

    /// Chance that this arm is really better than `other`, from
    /// [`COMPARE_DRAWS`] Thompson draws of each. The same seed gives the
    /// same answer, so a suggestion made from it can be checked again.
    pub fn beats(&self, other: &Belief, seed: u64) -> f32 {
        let mut rng = fastrand::Rng::with_seed(seed);
        let (mine, theirs) = (self.arm(), other.arm());
        let wins = (0..COMPARE_DRAWS)
            .filter(|_| mine.thompson_sample(&mut rng) > theirs.thompson_sample(&mut rng))
            .count();
        wins as f32 / COMPARE_DRAWS as f32
    }

    fn arm(&self) -> BayesianFilterArm {
        BayesianFilterArm {
            alpha: self.alpha,
            beta: self.beta,
            drift_rate: FORGET_RATE,
            last_obs_step: 0,
        }
    }
}
