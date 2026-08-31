//! NPC combat behaviour — nerve, and flying rather than sliding.
//!
//! Elite's ships fled when they were hurt. That one behaviour is why fuel
//! injectors mattered, why a wounded raider was a decision (chase it, or let it
//! go and hold your position?), and why the galaxy felt inhabited rather than
//! staffed by targets.
//!
//! Drift had one behaviour for every hostile: close to 35 units, orbit, fire on a
//! timer, die. It never fled, never broke off, never varied by ship class
//! (REVIEW.md 3.9). It also wrote `position` directly instead of stepping the
//! flight model, so NPCs carried no inertia and could not be *out-flown* — only
//! out-shot.
//!
//! This module fixes both, engine-free and tested: [`stance`] decides what a ship
//! is trying to do, and [`steer`] turns that into the same [`Controls`] a player
//! would push, so an NPC is flown through [`Ship::step`] and obeys the same
//! physics — turn rate, thrust, drag, and its hull's own top speed.

use glam::Vec3;

use crate::flight::{Controls, Ship};

/// What a ship is trying to do right now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stance {
    /// Too far to fight: hold this stretch of the lane.
    Hold,
    /// Close the distance.
    Close,
    /// In the knife-fight band: circle, and keep shooting.
    Orbit,
    /// Hurt. Run.
    Flee,
}

/// The hull fraction at which a ship of `hull` structure loses its nerve.
///
/// There is no "morale" field in the ship schema and inventing one would push a
/// balance decision into content that content cannot see the consequences of. So
/// it comes from the stat that already says how much punishment a hull was built
/// to take: heavier ships hold on longer. A Pirate Raider (60) breaks at 39%
/// hull, a Cobra (100) at 35%, a Navy Frigate (200) at 25%, a Python (250) at
/// 20% — which reads about right for a raider, a trader and a warship.
pub fn flee_threshold(hull: u32) -> f32 {
    (0.45 - hull as f32 / 1000.0).clamp(0.10, 0.45)
}

/// Decide a stance from the ship's condition and the range to its target.
///
/// Order matters: fear comes first. A ship at 10% hull does not press an attack
/// because the geometry happens to be good.
pub fn stance(hull_frac: f32, distance: f32, flee_at: f32, engage_range: f32, orbit_range: f32) -> Stance {
    if hull_frac <= flee_at {
        return Stance::Flee;
    }
    if distance > engage_range {
        return Stance::Hold;
    }
    if distance > orbit_range {
        return Stance::Close;
    }
    Stance::Orbit
}

/// Flight controls that turn `ship` toward `aim` and hold `throttle`.
///
/// Yaw and pitch are proportional to the target's offset in the ship's *own*
/// frame, which is exactly what a pilot does: put the nose on it. Roll is left
/// alone — an NPC rolling for the camera is noise, and the turn is already
/// available on the other two axes.
///
/// The deflections are unit-scaled and clamped, so the ship turns at its hull's
/// own rate ([`crate::flight::Handling`]) and no faster: a Python cannot suddenly
/// fly like a raider because the AI asked it to.
pub fn steer(ship: &Ship, aim: Vec3, throttle: f32) -> Controls {
    let to = aim - ship.position;
    if to.length_squared() < 1e-6 {
        return Controls { thrust: throttle, ..Controls::default() };
    }
    // Into the ship's local frame: -Z forward, +Y up, +X right.
    let local = ship.rotation.inverse() * to.normalize();
    // Yaw is positive to the left (see `Ship::step`'s `EulerRot::YXZ`), so a
    // target off to the right (+X) needs a negative yaw.
    let yaw = (-local.x * 2.0).clamp(-1.0, 1.0);
    let pitch = (local.y * 2.0).clamp(-1.0, 1.0);
    Controls { thrust: throttle, pitch, yaw, roll: 0.0 }
}

/// Where a fleeing ship should point: directly away from what is hurting it.
pub fn flee_point(ship: &Ship, threat: Vec3, distance: f32) -> Vec3 {
    let away = (ship.position - threat).normalize_or(Vec3::Z);
    ship.position + away * distance
}

/// A point on a circle around `target`, for orbiting: perpendicular to the line
/// of sight, in the horizontal plane, on the given `sense` (+1 or -1).
///
/// Orbiting rather than sitting still is what makes a hostile a *strafing* target
/// the player has to keep leading.
pub fn orbit_point(ship: &Ship, target: Vec3, sense: f32, lead: f32) -> Vec3 {
    let to = target - ship.position;
    let tangent = to.cross(Vec3::Y).normalize_or_zero() * sense;
    target + tangent * lead
}

#[cfg(test)]
mod tests {
    use super::*;
    use glam::Quat;

    fn ship_at(position: Vec3, rotation: Quat) -> Ship {
        Ship { position, rotation, ..Ship::default() }
    }

    #[test]
    fn heavier_hulls_hold_their_nerve_longer() {
        let raider = flee_threshold(60);
        let cobra = flee_threshold(100);
        let frigate = flee_threshold(200);
        let python = flee_threshold(250);
        assert!(raider > cobra && cobra > frigate && frigate > python);
        // And nobody is either fearless or useless.
        for h in [0, 1, 500, 10_000] {
            let t = flee_threshold(h);
            assert!((0.10..=0.45).contains(&t), "hull {h} -> {t}");
        }
    }

    #[test]
    fn a_hurt_ship_runs_even_from_a_perfect_firing_position() {
        // Fear comes before geometry: this is the behaviour the whole module
        // exists for, and the reason a wounded raider is a decision.
        assert_eq!(stance(0.2, 10.0, 0.35, 1200.0, 35.0), Stance::Flee);
    }

    #[test]
    fn a_healthy_ship_closes_then_orbits() {
        assert_eq!(stance(1.0, 5000.0, 0.35, 1200.0, 35.0), Stance::Hold);
        assert_eq!(stance(1.0, 400.0, 0.35, 1200.0, 35.0), Stance::Close);
        assert_eq!(stance(1.0, 20.0, 0.35, 1200.0, 35.0), Stance::Orbit);
    }

    #[test]
    fn steering_turns_toward_a_target_off_the_nose() {
        // Facing -Z; target off to the right (+X) should yaw right (negative).
        let s = ship_at(Vec3::ZERO, Quat::IDENTITY);
        let right = steer(&s, Vec3::new(100.0, 0.0, -100.0), 1.0);
        assert!(right.yaw < 0.0, "a target to the right yaws right: {}", right.yaw);

        let left = steer(&s, Vec3::new(-100.0, 0.0, -100.0), 1.0);
        assert!(left.yaw > 0.0);

        let above = steer(&s, Vec3::new(0.0, 100.0, -100.0), 1.0);
        assert!(above.pitch > 0.0, "a target above pitches up: {}", above.pitch);
    }

    #[test]
    fn steering_at_a_target_dead_ahead_asks_for_no_turn() {
        let s = ship_at(Vec3::ZERO, Quat::IDENTITY);
        let c = steer(&s, Vec3::new(0.0, 0.0, -100.0), 1.0);
        assert!(c.yaw.abs() < 1e-5 && c.pitch.abs() < 1e-5);
        assert_eq!(c.thrust, 1.0);
    }

    #[test]
    fn steering_never_exceeds_full_deflection() {
        // Controls outside [-1, 1] would let the AI turn faster than the hull can,
        // which is exactly the "cannot be out-flown" problem being fixed.
        let s = ship_at(Vec3::ZERO, Quat::IDENTITY);
        for target in [Vec3::X * 1e6, Vec3::NEG_Y * 1e6, Vec3::Z * 1e6] {
            let c = steer(&s, target, 1.0);
            assert!(c.yaw.abs() <= 1.0 && c.pitch.abs() <= 1.0);
        }
    }

    #[test]
    fn steering_actually_brings_the_nose_around_over_time() {
        // The end-to-end claim: an NPC flown through `Ship::step` under these
        // controls converges on its target instead of snapping to it.
        let mut s = ship_at(Vec3::ZERO, Quat::IDENTITY);
        let target = Vec3::new(300.0, 0.0, 0.0); // 90 degrees off the nose
        let mut best = -1.0_f32;
        for _ in 0..240 {
            let c = steer(&s, target, 1.0);
            s.step(&c, 1.0 / 60.0);
            let facing = s.forward().dot((target - s.position).normalize_or_zero());
            best = best.max(facing);
        }
        assert!(best > 0.95, "the nose comes around: best alignment {best}");
    }

    #[test]
    fn a_fleeing_ship_heads_away_from_the_threat() {
        let s = ship_at(Vec3::ZERO, Quat::IDENTITY);
        let threat = Vec3::new(0.0, 0.0, -50.0);
        let run = flee_point(&s, threat, 500.0);
        assert!(run.z > 0.0, "away from a threat ahead is behind: {run}");
        assert!((run.length() - 500.0).abs() < 1e-3);
    }

    #[test]
    fn orbit_points_lie_off_the_line_of_sight_on_the_chosen_sense() {
        let s = ship_at(Vec3::new(0.0, 0.0, 50.0), Quat::IDENTITY);
        let target = Vec3::ZERO;
        let a = orbit_point(&s, target, 1.0, 30.0);
        let b = orbit_point(&s, target, -1.0, 30.0);
        assert!((a - target).dot(b - target) < 0.0, "the two senses circle opposite ways");
    }
}
