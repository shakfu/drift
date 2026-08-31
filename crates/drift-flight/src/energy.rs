//! The energy bank — one contested resource.
//!
//! Elite fed shields, lasers and ECM from a single bank, and that one decision is
//! what made combat a *decision*. Every trigger pull was taken against your own
//! survivability: shoot now and your shields come back slower, hold fire and they
//! recover. Nothing else in the game had to be tuned to make a firefight tense.
//!
//! Drift had three pools that never competed — hull and shield in
//! [`crate::combat`], laser heat in [`crate::weapons`], and a standalone ECM
//! cooldown — so firing cost nothing but your own rate of fire, and there was no
//! decision in the cockpit, only a rate limit (REVIEW.md 3.8).
//!
//! So: one [`EnergyBank`], recharging steadily, drawn on by
//!
//! - **firing** (per shot, or per second for a beam),
//! - **shield recovery** (the shield only comes back while there is energy to
//!   push into it), and
//! - **ECM** (a large, deliberate bite).
//!
//! The heat model stays. It answers a different question — how long you may hold
//! the trigger *down* — where energy answers how much you can afford to shoot at
//! all. Together they make sustained fire cost something both immediately and
//! cumulatively.

/// Energy per point of hull-plus-shield: how a hull's content stats set the size
/// of its bank. A bigger ship carries a bigger generator.
pub const CAPACITY_PER_POINT: f32 = 1.0;
/// Fraction of the bank recharged per second.
pub const RECHARGE_FRACTION: f32 = 0.14;
/// Energy spent per point of shield restored. Recovery is the bank's biggest
/// standing customer, which is what puts it in competition with the trigger.
pub const SHIELD_ENERGY_PER_POINT: f32 = 1.6;

/// A ship's single energy reserve.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EnergyBank {
    pub level: f32,
    pub capacity: f32,
    /// Points restored per second.
    pub recharge: f32,
}

impl EnergyBank {
    /// A full bank sized for a hull with `hull` structure and `shield` points.
    pub fn from_stats(hull: u32, shield: u32) -> Self {
        let capacity = ((hull + shield) as f32 * CAPACITY_PER_POINT).max(1.0);
        Self {
            level: capacity,
            capacity,
            recharge: capacity * RECHARGE_FRACTION,
        }
    }

    /// Spend `amount` if the bank can cover it. Returns whether it could.
    ///
    /// All-or-nothing on purpose: a laser that fires at a quarter strength because
    /// the bank is low is a mushy rule a pilot cannot plan around. Either the shot
    /// happens or the gauge tells you why it did not.
    pub fn draw(&mut self, amount: f32) -> bool {
        if amount <= 0.0 {
            return true;
        }
        if self.level < amount {
            return false;
        }
        self.level -= amount;
        true
    }

    /// Spend up to `amount`, returning what was actually available. For
    /// continuous draws (a beam, shield recovery) where a partial second of
    /// output is meaningful.
    pub fn draw_partial(&mut self, amount: f32) -> f32 {
        let taken = self.level.min(amount.max(0.0));
        self.level -= taken;
        taken
    }

    /// Recharge for `dt` seconds.
    pub fn regen(&mut self, dt: f32) {
        self.level = (self.level + self.recharge * dt).min(self.capacity);
    }

    /// Fill fraction, for a gauge.
    pub fn frac(&self) -> f32 {
        if self.capacity > 0.0 {
            (self.level / self.capacity).clamp(0.0, 1.0)
        } else {
            0.0
        }
    }

    /// How much shield `dt` seconds of recovery can afford at `regen` points per
    /// second, spending the energy it takes.
    ///
    /// This is the competition made concrete: whatever the lasers drew is shield
    /// that does not come back.
    pub fn afford_shield(&mut self, regen: f32, dt: f32) -> f32 {
        let wanted = regen * dt;
        if wanted <= 0.0 {
            return 0.0;
        }
        let spent = self.draw_partial(wanted * SHIELD_ENERGY_PER_POINT);
        spent / SHIELD_ENERGY_PER_POINT
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cobra() -> EnergyBank {
        // The reference hull: 100 structure, 50 shield.
        EnergyBank::from_stats(100, 50)
    }

    #[test]
    fn a_fresh_bank_is_full_and_sized_by_the_hull() {
        let b = cobra();
        assert_eq!(b.capacity, 150.0);
        assert_eq!(b.level, b.capacity);
        assert_eq!(b.frac(), 1.0);

        // A heavier ship carries more.
        assert!(EnergyBank::from_stats(250, 120).capacity > b.capacity);
    }

    #[test]
    fn a_draw_the_bank_cannot_cover_is_refused_outright() {
        let mut b = cobra();
        assert!(b.draw(140.0));
        assert!(!b.draw(20.0), "not enough left, so the shot does not happen");
        assert_eq!(b.level, 10.0, "and nothing is spent on a refused draw");
    }

    #[test]
    fn recharge_stops_at_capacity() {
        let mut b = cobra();
        b.draw(100.0);
        for _ in 0..1000 {
            b.regen(0.1);
        }
        assert_eq!(b.level, b.capacity);
    }

    #[test]
    fn firing_costs_shield_recovery() {
        // The whole point of one bank: what the lasers spend is shield that does
        // not come back. Same elapsed time, same regen rate, different outcome
        // depending on whether the pilot was shooting.
        // Drain the bank flat, so one second of recharge is the entire budget and
        // the shield is asking for more than it can fund either way.
        let quiet = {
            let mut b = cobra();
            b.draw(b.capacity);
            b.regen(1.0);
            b.afford_shield(20.0, 1.0)
        };
        let shooting = {
            let mut b = cobra();
            b.draw(b.capacity);
            b.regen(1.0);
            b.draw_partial(8.0); // held the trigger during that second
            b.afford_shield(20.0, 1.0)
        };
        assert!(
            shooting < quiet,
            "shooting must cost shield recovery: {shooting} vs {quiet}"
        );
    }

    #[test]
    fn shield_recovery_is_capped_by_the_bank_not_the_regen_rate() {
        let mut b = cobra();
        b.draw(b.capacity - 8.0); // 8 points of energy left
        let restored = b.afford_shield(100.0, 1.0);
        assert!(
            (restored - 8.0 / SHIELD_ENERGY_PER_POINT).abs() < 1e-4,
            "an empty bank cannot fund a fast shield: {restored}"
        );
        assert_eq!(b.level, 0.0);
    }

    #[test]
    fn a_full_bank_funds_recovery_at_the_ships_own_rate() {
        let mut b = cobra();
        assert!((b.afford_shield(2.5, 1.0) - 2.5).abs() < 1e-4, "no throttling when flush");
    }

    #[test]
    fn a_zero_draw_always_succeeds() {
        let mut b = cobra();
        b.draw(b.capacity);
        assert!(b.draw(0.0), "an unarmed weapon is not blocked by an empty bank");
    }
}
