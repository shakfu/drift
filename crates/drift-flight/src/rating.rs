//! Combat rating — the only score.
//!
//! Elite's title ladder (Harmless → Mostly Harmless → … → Elite) was the whole of
//! its scoring, and it was enough: an exponential kill count, a name that changed
//! about once a fortnight, and one number every player could quote about
//! themselves. Drift tracked kills into `piracy_stats.pirates_destroyed` and paid
//! a bounty, and tracked the player's *legal* standing in [`crate::nav`] — but had
//! nothing that grew monotonically with skill, so there was no answer to "how good
//! am I?" (REVIEW.md 3.3).
//!
//! The names are Elite's. The thresholds keep Elite's *shape* — each rung roughly
//! double the last — but not its absolute numbers: Elite asked for 6,400 kills to
//! make the top rung, which suited a game you played for a year and does not suit
//! Drift's pirate density. They are one table, deliberately easy to retune once
//! somebody has actually played a career through.

/// The ladder, lowest first: the kills needed to hold each title.
///
/// Doubling, so every rung takes as long as everything before it put together —
/// which is what made the last one mean something.
const LADDER: [(u32, &str); 9] = [
    (0, "HARMLESS"),
    (4, "MOSTLY HARMLESS"),
    (8, "POOR"),
    (16, "AVERAGE"),
    (32, "ABOVE AVERAGE"),
    (64, "COMPETENT"),
    (128, "DANGEROUS"),
    (256, "DEADLY"),
    (512, "ELITE"),
];

/// A pilot's lifetime combat record.
///
/// Lifetime, not per-session: the point of a ladder is that it survives the
/// journey home, which is why this rides the save file (see [`crate::save`]).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Rating {
    pub kills: u32,
}

impl Rating {
    pub fn new(kills: u32) -> Self {
        Self { kills }
    }

    /// Record a confirmed kill.
    pub fn record_kill(&mut self) {
        self.kills = self.kills.saturating_add(1);
    }

    /// The pilot's current title.
    pub fn title(&self) -> &'static str {
        LADDER
            .iter()
            .rev()
            .find(|(need, _)| self.kills >= *need)
            .map(|(_, name)| *name)
            .unwrap_or("HARMLESS")
    }

    /// Kills still needed for the next rung, or `None` at the top of the ladder.
    ///
    /// Shown on the HUD because a ladder you cannot see the next rung of is not a
    /// ladder — it is a number.
    pub fn to_next(&self) -> Option<u32> {
        LADDER
            .iter()
            .find(|(need, _)| self.kills < *need)
            .map(|(need, _)| need - self.kills)
    }

    /// Whether this kill has just earned a new title — the moment worth telling
    /// the player about.
    pub fn promoted_by_last_kill(&self) -> bool {
        self.kills > 0 && LADDER.iter().any(|(need, _)| *need == self.kills)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_pilot_is_harmless() {
        assert_eq!(Rating::default().title(), "HARMLESS");
        assert_eq!(Rating::default().to_next(), Some(4));
    }

    #[test]
    fn the_title_climbs_with_kills_and_never_falls() {
        let mut r = Rating::default();
        let mut seen = vec![r.title()];
        for _ in 0..512 {
            r.record_kill();
            if *seen.last().unwrap() != r.title() {
                seen.push(r.title());
            }
        }
        assert_eq!(
            seen,
            vec![
                "HARMLESS",
                "MOSTLY HARMLESS",
                "POOR",
                "AVERAGE",
                "ABOVE AVERAGE",
                "COMPETENT",
                "DANGEROUS",
                "DEADLY",
                "ELITE",
            ],
            "every rung is reachable, in order"
        );
    }

    #[test]
    fn the_ladder_is_exponential() {
        // The shape is the point: each rung costs as much as everything below it.
        // A linear ladder would make the last title arrive on a schedule rather
        // than as an achievement.
        for w in LADDER.windows(2).skip(1) {
            let (a, b) = (w[0].0, w[1].0);
            assert_eq!(b, a * 2, "{a} -> {b} should double");
        }
    }

    #[test]
    fn elite_is_the_top_and_stays_there() {
        let mut r = Rating::new(512);
        assert_eq!(r.title(), "ELITE");
        assert_eq!(r.to_next(), None, "nothing left to climb");
        r.record_kill();
        assert_eq!(r.title(), "ELITE");
    }

    #[test]
    fn promotion_is_flagged_exactly_on_the_kill_that_earns_it() {
        let mut r = Rating::new(3);
        assert!(!r.promoted_by_last_kill());
        r.record_kill(); // 4 — Mostly Harmless
        assert!(r.promoted_by_last_kill());
        r.record_kill(); // 5 — nothing
        assert!(!r.promoted_by_last_kill());
    }

    #[test]
    fn a_kill_count_saturates_rather_than_wrapping() {
        // A wrapped counter would demote a career pilot to Harmless.
        let mut r = Rating::new(u32::MAX);
        r.record_kill();
        assert_eq!(r.kills, u32::MAX);
        assert_eq!(r.title(), "ELITE");
    }
}
