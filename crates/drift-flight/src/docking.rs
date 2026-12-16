//! Docking — the skill test, and the reason a docking computer is worth buying.
//!
//! Docking used to be: fly within twenty units of the station's centre and press
//! `Space`. No slot to thread, no alignment, no failure state — despite the
//! station already being modelled as a rolling Coriolis with a real aperture
//! (REVIEW.md 3.4). That mattered twice over. Elite's docking was a genuine skill
//! gate, *and* it was the only reason the 1,500cr docking computer was the most
//! satisfying purchase in the game. No test, no reason for the item.
//!
//! So a dock now asks for four things at once, which is what makes it hard:
//!
//! 1. **Be at the slot**, not merely near the station — inside [`SLOT_RADIUS`] of
//!    the aperture's centre.
//! 2. **Come in down the axis**, nose pointed into the slot ([`APPROACH_COS`]).
//! 3. **Match the roll.** The station turns; the aperture is a letterbox. Your
//!    wings have to line up with it ([`ROLL_COS`]), which means rolling with a
//!    rotating target while still flying straight.
//! 4. **Be slow** ([`SPEED_LIMIT`]).
//!
//! Get it wrong and you are not punished for *trying* — an approach that is merely
//! not yet right is [`Verdict::Refused`], with the reason, so the HUD can coach.
//! You are punished for hitting the station: [`collision`] reports a hull strike
//! for flying into the structure at speed while not lined up.
//!
//! Engine-agnostic and unit-tested, like [`crate::nav`] and [`crate::targeting`];
//! the Bevy app reads the station's live transform and calls in here.

use glam::Vec3;

/// How close to the slot's centre the ship must be, m.
pub const SLOT_RADIUS: f32 = 680.0;
/// Cosine of the maximum angle between the ship's nose and the docking axis
/// (~20°). Fly in facing the slot, not sideways past it.
pub const APPROACH_COS: f32 = 0.94;
/// Cosine of the maximum roll error against the aperture (~30°). The aperture is
/// a letterbox with two-fold symmetry, so either way up counts.
pub const ROLL_COS: f32 = 0.86;
/// Fastest you may be moving when you cross the threshold, m/s (about a third
/// of a Cobra's top speed).
pub const SPEED_LIMIT: f32 = 110.0;
/// The radius of the station's structure. Inside this and not cleared to dock is
/// a collision.
pub const HULL_RADIUS: f32 = 930.0;
/// Damage a collision does per m/s of impact speed.
pub const COLLISION_DAMAGE_PER_SPEED: f32 = 0.36;

/// The station's docking slot, in world space, as it is *right now* — it moves,
/// because the station rotates.
#[derive(Debug, Clone, Copy)]
pub struct Slot {
    /// The centre of the aperture.
    pub position: Vec3,
    /// The outward normal of the slot: the direction an arriving ship comes
    /// *from*. A ship docks by flying along `-axis`.
    pub axis: Vec3,
    /// The aperture's long direction, which rotates with the station. The ship's
    /// own up (or down) has to line up with this.
    pub up: Vec3,
}

/// Why an approach was refused. Each maps to one line of HUD coaching.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fault {
    /// Near the station but not lined up with the aperture.
    OffCentre,
    /// Not pointing into the slot.
    OffAxis,
    /// Wings not matched to the letterbox.
    RollMismatch,
    /// Coming in too hot.
    TooFast,
}

impl Fault {
    /// A short instruction, not a scolding — this is the HUD talking a pilot in.
    pub fn hint(self) -> &'static str {
        match self {
            Fault::OffCentre => "LINE UP WITH THE SLOT",
            Fault::OffAxis => "NOSE INTO THE SLOT",
            Fault::RollMismatch => "MATCH THE SLOT'S ROLL",
            Fault::TooFast => "TOO FAST",
        }
    }
}

/// The state of an approach.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    /// Not on approach at all; the station is just somewhere out there.
    Away,
    /// On approach, but one thing is wrong. The *first* fault in the order a
    /// pilot would fix them: get to the slot, point at it, roll to it, slow down.
    Refused(Fault),
    /// Cleared: press to dock.
    Cleared,
}

/// Judge an approach.
///
/// `nose` and `up` are the ship's unit forward and up vectors; `speed` is its
/// speed in m/s.
pub fn evaluate(position: Vec3, nose: Vec3, up: Vec3, speed: f32, slot: &Slot) -> Verdict {
    let to_slot = slot.position - position;
    let distance = to_slot.length();
    // Beyond a couple of slot radii there is no approach to judge; the HUD should
    // say nothing rather than nag from a kilometre away.
    if distance > SLOT_RADIUS * 3.0 {
        return Verdict::Away;
    }
    if distance > SLOT_RADIUS {
        return Verdict::Refused(Fault::OffCentre);
    }
    // Are we coming in down the axis? The nose must oppose the outward normal.
    if nose.dot(-slot.axis) < APPROACH_COS {
        return Verdict::Refused(Fault::OffAxis);
    }
    // Roll: the aperture is a letterbox, so either way up will do.
    if up.dot(slot.up).abs() < ROLL_COS {
        return Verdict::Refused(Fault::RollMismatch);
    }
    if speed > SPEED_LIMIT {
        return Verdict::Refused(Fault::TooFast);
    }
    Verdict::Cleared
}

/// Hull damage from flying into the station, or `None` for a clean pass.
///
/// A ship inside the structure's radius that is *not* cleared to dock has hit it.
/// The damage scales with speed, so brushing the hull while lining up is a
/// warning and arriving at cruise is a disaster.
pub fn collision(position: Vec3, speed: f32, station: Vec3, verdict: Verdict) -> Option<f32> {
    if verdict == Verdict::Cleared {
        return None;
    }
    if position.distance(station) > HULL_RADIUS {
        return None;
    }
    Some((speed * COLLISION_DAMAGE_PER_SPEED).max(1.0))
}

#[cfg(test)]
mod tests {
    use super::*;
    use glam::Quat;

    /// A slot at the origin, opening along `+Z` (so a ship approaches from `+Z`
    /// flying toward `-Z`), with its letterbox lying along `+Y`.
    fn slot() -> Slot {
        Slot {
            position: Vec3::ZERO,
            axis: Vec3::Z,
            up: Vec3::Y,
        }
    }

    /// A textbook approach: on the axis, nose in, wings matched, slow.
    fn good() -> (Vec3, Vec3, Vec3, f32) {
        (Vec3::new(0.0, 0.0, 310.0), Vec3::NEG_Z, Vec3::Y, 20.0)
    }

    #[test]
    fn a_correct_approach_is_cleared() {
        let (p, n, u, s) = good();
        assert_eq!(evaluate(p, n, u, s, &slot()), Verdict::Cleared);
    }

    #[test]
    fn being_near_the_station_is_not_being_at_the_slot() {
        // The old rule was "within 20 m of the station centre". Sitting off to
        // the side of the aperture must no longer count as a dock.
        let (_, n, u, s) = good();
        let beside = Vec3::new(0.0, 1_240.0, 310.0);
        assert_eq!(evaluate(beside, n, u, s, &slot()), Verdict::Refused(Fault::OffCentre));
    }

    #[test]
    fn far_away_is_silent_rather_than_refused() {
        let (_, n, u, s) = good();
        let far = Vec3::new(0.0, 0.0, 15_500.0);
        assert_eq!(evaluate(far, n, u, s, &slot()), Verdict::Away, "no nagging from range");
    }

    #[test]
    fn flying_past_sideways_is_refused() {
        let (p, _, u, s) = good();
        assert_eq!(evaluate(p, Vec3::X, u, s, &slot()), Verdict::Refused(Fault::OffAxis));
    }

    #[test]
    fn the_roll_has_to_match_the_letterbox() {
        // Wings across the aperture instead of along it.
        let (p, n, _, s) = good();
        assert_eq!(
            evaluate(p, n, Vec3::X, s, &slot()),
            Verdict::Refused(Fault::RollMismatch)
        );
    }

    #[test]
    fn either_way_up_docks_because_the_slot_is_a_letterbox() {
        // A rectangle has two-fold symmetry: rolling 180° is still lined up, and
        // demanding otherwise would be a tolerance the shape does not justify.
        let (p, n, _, s) = good();
        assert_eq!(evaluate(p, n, Vec3::NEG_Y, s, &slot()), Verdict::Cleared);
    }

    #[test]
    fn a_small_roll_error_is_forgiven_and_a_large_one_is_not() {
        let (p, n, _, s) = good();
        let roll = |deg: f32| Quat::from_rotation_z(deg.to_radians()) * Vec3::Y;
        assert_eq!(evaluate(p, n, roll(20.0), s, &slot()), Verdict::Cleared);
        assert_eq!(
            evaluate(p, n, roll(50.0), s, &slot()),
            Verdict::Refused(Fault::RollMismatch)
        );
    }

    #[test]
    fn arriving_too_fast_is_refused_even_when_lined_up() {
        let (p, n, u, _) = good();
        assert_eq!(
            evaluate(p, n, u, SPEED_LIMIT + 1.0, &slot()),
            Verdict::Refused(Fault::TooFast)
        );
    }

    #[test]
    fn faults_are_reported_in_the_order_a_pilot_would_fix_them() {
        // Everything wrong at once: the pilot should be told to get to the slot
        // first, not to slow down while still a kilometre off to one side.
        let wrong = Vec3::new(0.0, 1_240.0, 310.0);
        assert_eq!(
            evaluate(wrong, Vec3::X, Vec3::X, 900.0, &slot()),
            Verdict::Refused(Fault::OffCentre)
        );
    }

    #[test]
    fn flying_into_the_structure_hurts_and_docking_does_not() {
        let inside = Vec3::new(0.0, 0.0, 155.0);
        let hit = collision(inside, 250.0, Vec3::ZERO, Verdict::Refused(Fault::OffAxis));
        assert!(hit.is_some_and(|d| d > 50.0), "hitting it at speed is a disaster");

        let brush = collision(inside, 2.0, Vec3::ZERO, Verdict::Refused(Fault::OffAxis));
        assert!(brush.is_some_and(|d| d < 10.0), "a slow brush is a warning");

        assert_eq!(
            collision(inside, 20.0, Vec3::ZERO, Verdict::Cleared),
            None,
            "a cleared ship is docking, not crashing"
        );
        assert_eq!(
            collision(Vec3::new(0.0, 0.0, 6_200.0), 500.0, Vec3::ZERO, Verdict::Away),
            None,
            "nothing to hit out here"
        );
    }
}
