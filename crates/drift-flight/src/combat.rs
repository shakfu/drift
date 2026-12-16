//! Real-time combat health — the engine-agnostic damage model for M3.
//!
//! A [`Health`] carries hull and a regenerating shield. Damage is absorbed by the
//! shield first and only spills into the hull once the shield is down; a ship dies
//! when its hull reaches zero. This mirrors the headless `drift-combat` rule, but
//! in render-space `f32` and with no graphics or AI attached, so it is unit-tested
//! here and simply wrapped as a component by the Bevy app.
//!
//! Real-time combat is a *client-side* layer for the player's own fights: it is
//! authoritative for what happens in the cockpit, and reports outcomes back to the
//! abstract simulation as commands. It is not itself part of the deterministic sim.

/// Hull and shield for a combatant in a real-time fight.
#[derive(Debug, Clone, Copy)]
pub struct Health {
    pub hull: f32,
    pub max_hull: f32,
    pub shield: f32,
    pub max_shield: f32,
    pub shield_regen: f32,
}

/// How a hull's content stats scale into flight-layer health.
///
/// `ShipDef::hull` / `CombatStats::shield` are the simulation's numbers and
/// `shield_regen` is *per economy tick*, not per second. These three constants are
/// set so the reference hull (a Cobra Mk III: hull 100, shield 50, regen 1.0)
/// comes out at exactly the 120 / 60 / 2.5 the player flew with when every ship's
/// health was hardcoded — so putting the data in charge (REVIEW.md 3.11) changes
/// what a *Python* or a *Navy Frigate* is made of without re-tuning the player's
/// own ship out from under an untested balance.
pub const HULL_SCALE: f32 = 1.2;
pub const SHIELD_SCALE: f32 = 1.2;
pub const REGEN_SCALE: f32 = 2.5;

impl Health {
    /// Build health from a hull's content stats: `ShipDef::hull` plus the optional
    /// `CombatStats` shield and regeneration. An unarmed civilian (no combat
    /// block) has hull only.
    ///
    /// Scaled by [`HULL_SCALE`], [`SHIELD_SCALE`] and [`REGEN_SCALE`]; see those
    /// for why the numbers are not used raw.
    pub fn from_stats(hull: u32, shield: Option<(u32, f64)>) -> Self {
        let (shield, regen) = shield.unwrap_or((0, 0.0));
        Self::new(
            hull as f32 * HULL_SCALE,
            shield as f32 * SHIELD_SCALE,
            regen as f32 * REGEN_SCALE,
        )
    }

    /// A ship with `hull` structure and a `shield` that regenerates `regen` points
    /// per second up to its starting value. The starting `hull`/`shield` are taken
    /// as the maxima, so [`hull_frac`](Self::hull_frac) and
    /// [`shield_frac`](Self::shield_frac) read as gauge fills.
    pub fn new(hull: f32, shield: f32, regen: f32) -> Self {
        Self { hull, max_hull: hull, shield, max_shield: shield, shield_regen: regen }
    }

    /// Hull as a fraction of maximum, for a gauge (0 if it has no hull).
    pub fn hull_frac(&self) -> f32 {
        if self.max_hull > 0.0 {
            (self.hull / self.max_hull).clamp(0.0, 1.0)
        } else {
            0.0
        }
    }

    /// Apply `amount` damage: the shield absorbs first, the remainder cuts hull.
    pub fn take_damage(&mut self, amount: f32) {
        let absorbed = self.shield.min(amount);
        self.shield -= absorbed;
        self.hull -= amount - absorbed;
    }

    /// Whether the ship is still flying.
    pub fn alive(&self) -> bool {
        self.hull > 0.0
    }

    /// Regenerate the shield toward its maximum.
    pub fn regen(&mut self, dt: f32) {
        self.shield = (self.shield + self.shield_regen * dt).min(self.max_shield);
    }

    /// Shield as a fraction of maximum, for a bar (0 if it has no shield).
    pub fn shield_frac(&self) -> f32 {
        if self.max_shield > 0.0 {
            (self.shield / self.max_shield).clamp(0.0, 1.0)
        } else {
            0.0
        }
    }
}

/// Who fired a bolt, and who a ship fights for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Faction {
    Player,
    Hostile,
    Navy,
    /// Unarmed traffic. Fires nothing; shooting one is a crime.
    Civilian,
}

impl Faction {
    /// Whether a bolt this faction fired strikes a `target` ship. Navy bolts
    /// strike the player only when `player_wanted`; a player bolt that strikes
    /// the navy or a civilian is a crime ([`Faction::is_crime`]).
    pub fn hits(self, target: Faction, player_wanted: bool) -> bool {
        use Faction::*;
        match (self, target) {
            (Player, Hostile | Navy | Civilian) | (Hostile, Player | Navy | Civilian) | (Navy, Hostile) => true,
            (Navy, Player) => player_wanted,
            _ => false,
        }
    }

    /// Whether a hit by this faction on `target` adds to the player's bounty.
    pub fn is_crime(self, target: Faction) -> bool {
        self == Faction::Player && matches!(target, Faction::Navy | Faction::Civilian)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bolts_spare_their_own_side_and_the_police_spare_the_clean() {
        use Faction::*;
        for f in [Player, Hostile, Navy] {
            assert!(!f.hits(f, true), "{f:?} friendly fire");
        }
        assert!(Player.hits(Navy, false), "shooting the police lands (and is a crime)");
        assert!(Hostile.hits(Player, false) && Hostile.hits(Navy, false));
        assert!(Navy.hits(Hostile, false));
        assert!(!Navy.hits(Player, false), "a clean pilot in the crossfire is unharmed");
        assert!(Navy.hits(Player, true), "a wanted one is not");
        assert!(Player.hits(Civilian, false) && Hostile.hits(Civilian, false));
        assert!(!Navy.hits(Civilian, true), "the police do not shoot traffic");
        assert!(!Civilian.hits(Player, true), "civilians are unarmed");
    }

    #[test]
    fn only_the_player_shooting_the_innocent_is_a_crime() {
        use Faction::*;
        assert!(Player.is_crime(Navy) && Player.is_crime(Civilian));
        assert!(!Player.is_crime(Hostile));
        assert!(!Hostile.is_crime(Civilian) && !Navy.is_crime(Hostile));
    }

    #[test]
    fn shield_absorbs_before_hull() {
        let mut h = Health::new(100.0, 20.0, 0.0);
        h.take_damage(15.0);
        assert_eq!(h.shield, 5.0);
        assert_eq!(h.hull, 100.0, "hull untouched while shield holds");
        h.take_damage(15.0); // 5 to shield, 10 to hull
        assert_eq!(h.shield, 0.0);
        assert_eq!(h.hull, 90.0);
        assert!(h.alive());
    }

    #[test]
    fn hull_depletion_is_death() {
        let mut h = Health::new(10.0, 0.0, 0.0);
        h.take_damage(100.0);
        assert!(!h.alive());
    }

    #[test]
    fn the_reference_hull_keeps_the_numbers_it_was_tuned_with() {
        // A Cobra Mk III in `mods/core`: hull 100, shield 50, regen 1.0. The
        // scales exist so that hull comes out at exactly the 120 / 60 / 2.5 the
        // player flew before ship health was data-driven. If this drifts, the
        // player's own survivability changed as a side effect of a refactor.
        let h = Health::from_stats(100, Some((50, 1.0)));
        assert!((h.max_hull - 120.0).abs() < 1e-3, "hull {}", h.max_hull);
        assert!((h.max_shield - 60.0).abs() < 1e-3, "shield {}", h.max_shield);
        assert!((h.shield_regen - 2.5).abs() < 1e-3, "regen {}", h.shield_regen);
    }

    #[test]
    fn an_unarmed_civilian_has_hull_but_no_shield() {
        // A ship with no `combat` block (the core Shuttle) must not end up with a
        // divide-by-zero gauge or a shield it was never given.
        let h = Health::from_stats(60, None);
        assert_eq!(h.max_shield, 0.0);
        assert_eq!(h.shield_frac(), 0.0, "an absent shield reads as an empty gauge");
        assert!(h.alive());
        assert!((h.max_hull - 72.0).abs() < 1e-3);
    }

    #[test]
    fn heavier_hulls_are_tougher_than_lighter_ones() {
        // The point of the change: a Navy Frigate (hull 200 / shield 150) and a
        // Pirate Raider (hull 60 / shield 20) must no longer be near-identical.
        let navy = Health::from_stats(200, Some((150, 2.0)));
        let raider = Health::from_stats(60, Some((20, 0.5)));
        assert!(navy.max_hull > raider.max_hull * 3.0);
        assert!(navy.max_shield > raider.max_shield * 3.0);
    }

    #[test]
    fn shield_regen_caps_at_max() {
        let mut h = Health::new(100.0, 30.0, 5.0);
        h.shield = 0.0;
        h.regen(1.0);
        assert_eq!(h.shield, 5.0);
        for _ in 0..100 {
            h.regen(1.0);
        }
        assert_eq!(h.shield, 30.0, "regen cannot exceed max");
        assert_eq!(h.shield_frac(), 1.0);
    }
}
