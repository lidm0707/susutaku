//! Which card to take next.
//!
//! Every [`Drive`] looks at one fact of a card and gives a value; the
//! weighted sum goes through katgpt-core's sigmoid. A sigmoid, not a
//! softmax: a card's score never depends on which other cards are waiting.

use katgpt_core::float_order::cmp_for_max;
use katgpt_core::sigmoid;

/// A deadline this many days away pulls half as hard as one that is due.
pub const DEADLINE_NEAR_DAYS: f32 = 3.0;
/// How many days it takes the deadline pull to change clearly.
pub const DEADLINE_SCALE_DAYS: f32 = 2.0;
/// An agent nobody has run yet is expected to succeed this often.
pub const EXPECTED_UNKNOWN: f32 = 0.5;

/// How urgent a person marked the card.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Urgency {
    Low,
    #[default]
    Normal,
    High,
    Critical,
}

impl Urgency {
    const fn value(self) -> f32 {
        match self {
            Self::Low => -1.0,
            Self::Normal => 0.0,
            Self::High => 0.6,
            Self::Critical => 1.0,
        }
    }
}

/// What the drives know about one waiting card.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CardFacts {
    pub urgency: Urgency,
    /// Days until the deadline (negative = overdue); `None` = no deadline.
    pub days_left: Option<f32>,
    /// Place in its board column, 0 = top.
    pub position: u32,
    /// Chance that the card's agent succeeds (see `belief::Belief`).
    pub expected: f32,
}

impl Default for CardFacts {
    fn default() -> Self {
        Self {
            urgency: Urgency::Normal,
            days_left: None,
            position: 0,
            expected: EXPECTED_UNKNOWN,
        }
    }
}

/// One reason to take a card now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Drive {
    Priority,
    Deadline,
    Position,
    Experience,
}

impl Drive {
    pub const ALL: [Drive; 4] = [
        Drive::Priority,
        Drive::Deadline,
        Drive::Position,
        Drive::Experience,
    ];

    pub const fn name(self) -> &'static str {
        match self {
            Self::Priority => "priority",
            Self::Deadline => "deadline",
            Self::Position => "position",
            Self::Experience => "experience",
        }
    }

    /// How much this drive counts against the others.
    pub const fn weight(self) -> f32 {
        match self {
            Self::Priority => 1.2,
            Self::Deadline => 1.5,
            Self::Position => 0.5,
            Self::Experience => 1.0,
        }
    }

    /// What this drive says about the card: 0 = nothing, 1 = take it now,
    /// below 0 = rather not.
    pub fn value(self, card: &CardFacts) -> f32 {
        match self {
            Self::Priority => card.urgency.value(),
            Self::Deadline => card.days_left.map_or(0.0, |days| {
                sigmoid((DEADLINE_NEAR_DAYS - days) / DEADLINE_SCALE_DAYS)
            }),
            Self::Position => 1.0 / (1.0 + card.position as f32),
            Self::Experience => 2.0 * card.expected.clamp(0.0, 1.0) - 1.0,
        }
    }

    /// Weight times value: this drive's share of the sum.
    pub fn pull(self, card: &CardFacts) -> f32 {
        self.weight() * self.value(card)
    }
}

/// A card's score and what each drive added to it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Scored {
    /// 0..1; higher = sooner.
    pub score: f32,
    /// In the order of [`Drive::ALL`].
    pub pulls: [f32; Drive::ALL.len()],
}

pub fn score(card: &CardFacts) -> Scored {
    let pulls = Drive::ALL.map(|drive| drive.pull(card));
    Scored {
        score: sigmoid(pulls.iter().sum()),
        pulls,
    }
}

/// The cards by score, best first; equal scores keep the smaller id first.
pub fn rank(cards: &[(i64, CardFacts)]) -> Vec<(i64, Scored)> {
    let mut ranked: Vec<(i64, Scored)> = cards.iter().map(|(id, c)| (*id, score(c))).collect();
    ranked.sort_by(|a, b| cmp_for_max(b.1.score, a.1.score).then(a.0.cmp(&b.0)));
    ranked
}
