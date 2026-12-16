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
//! This module fixes both, engine-free and tested. A role's priority tree
//! (content, see [`drift_data::AiRoleDef`]) picks a behaviour through
//! [`Mind`]; [`steer`] turns that into the same [`Controls`] a player would push,
//! so an NPC is flown through [`Ship::step`] and obeys the same physics: turn
//! rate, thrust, drag, and its hull's own top speed.

use drift_data::{Behaviour, Condition, Configuration, Priority};
use glam::Vec3;

use crate::flight::{Controls, Ship};
use crate::nav::LegalStatus;
use crate::priority::{decide, Senses};

/// What one NPC can see when its tree runs. `T` identifies a contact.
pub struct View<'a, T> {
    pub position: Vec3,
    pub hull_frac: f32,
    /// Hull fraction at which this ship runs ([`flee_threshold`]).
    pub nerve: f32,
    pub engage_range: f32,
    /// Ships this NPC always fights.
    pub enemies: &'a [(T, Vec3)],
    /// Ships it fights only for their legal status (the player, to the police).
    pub suspects: &'a [(T, Vec3, LegalStatus)],
    /// Whatever last hit this ship ([`Mind::attacker`]) and where it is now.
    pub attacker: Option<(T, Vec3)>,
    /// Cargo canisters drifting in the scene.
    pub salvage: &'a [(T, Vec3)],
    /// Whether the victim has jettisoned this pack's [`cargo_demand`].
    pub demands_met: bool,
}

impl<T: Copy> View<'_, T> {
    fn in_range(&self, at: Vec3) -> bool {
        at.distance(self.position) <= self.engage_range
    }

    fn nearest(&self, candidates: impl Iterator<Item = (T, Vec3)>) -> Option<T> {
        candidates
            .min_by(|a, b| a.1.distance_squared(self.position).total_cmp(&b.1.distance_squared(self.position)))
            .map(|(t, _)| t)
    }

    /// Suspects in range whose status is at least `min`.
    fn wanted(&self, min: LegalStatus) -> impl Iterator<Item = (T, Vec3)> + '_ {
        self.suspects
            .iter()
            .filter(move |(_, at, status)| *status >= min && self.in_range(*at))
            .map(|(t, at, _)| (*t, *at))
    }
}

/// A [`View`] plus the target slot configurations write to.
struct Situation<'v, 'a, T> {
    view: &'v View<'a, T>,
    target: &'v mut Option<T>,
}

impl<T: Copy> Senses for Situation<'_, '_, T> {
    fn test(&mut self, c: Condition) -> bool {
        let v = self.view;
        match c {
            Condition::LosingCombat => v.hull_frac <= v.nerve,
            Condition::InCombat => v.enemies.iter().any(|(_, at)| v.in_range(*at)),
            Condition::ScannerContainsFugitive => v.wanted(LegalStatus::Fugitive).next().is_some(),
            Condition::ScannerContainsOffender => v.wanted(LegalStatus::Offender).next().is_some(),
            Condition::UnderAttack => v.attacker.is_some(),
            Condition::CargoDemandsMet => v.demands_met,
            Condition::ScannerContainsSalvage => v.salvage.iter().any(|(_, at)| v.in_range(*at)),
        }
    }

    fn configure(&mut self, c: Configuration) {
        let v = self.view;
        *self.target = match c {
            Configuration::AcquireNearestEnemy => v.nearest(v.enemies.iter().copied()),
            Configuration::AcquireFugitive => v.nearest(v.wanted(LegalStatus::Fugitive)),
            Configuration::AcquireOffender => v.nearest(v.wanted(LegalStatus::Offender)),
            Configuration::AcquireAttacker => v.attacker.map(|(t, _)| t),
            Configuration::AcquireSalvage => {
                v.nearest(v.salvage.iter().copied().filter(|(_, at)| v.in_range(*at)))
            }
        };
    }
}

/// Seconds an NPC remembers who last hit it.
pub const ATTACK_MEMORY: f32 = 15.0;

/// An NPC's current decision and when to revisit it.
#[derive(Debug, Clone)]
pub struct Mind<T> {
    pub behaviour: Behaviour,
    pub target: Option<T>,
    wake: f32,
    hull: f32,
    attacker: Option<T>,
    since_hit: f32,
}

impl<T> Default for Mind<T> {
    /// Undecided: the first [`Mind::due`] call returns true.
    fn default() -> Self {
        Self {
            behaviour: Behaviour::Idle,
            target: None,
            wake: 0.0,
            hull: 1.0,
            attacker: None,
            since_hit: f32::INFINITY,
        }
    }
}

impl<T: Copy + PartialEq> Mind<T> {
    /// Whether this ship is currently attacking `who`.
    pub fn attacking(&self, who: T) -> bool {
        self.behaviour == Behaviour::DestroyCurrentTarget && self.target == Some(who)
    }

    /// Record a hit from `who` and rethink at the next [`Mind::due`]. This is
    /// Oolite's reconsider-on-attack handler; it fires on shield hits too.
    pub fn attacked_by(&mut self, who: T) {
        self.attacker = Some(who);
        self.since_hit = 0.0;
        self.wake = 0.0;
    }

    /// Who hit this ship within [`ATTACK_MEMORY`] seconds.
    pub fn attacker(&self) -> Option<T> {
        self.attacker.filter(|_| self.since_hit < ATTACK_MEMORY)
    }

    /// Advance the timer by `dt`. True if the tree should run now: the timer
    /// expired, the hull took damage, a hit was recorded, or the target no
    /// longer exists.
    pub fn due(&mut self, dt: f32, hull_frac: f32, exists: impl Fn(T) -> bool) -> bool {
        self.wake -= dt;
        self.since_hit += dt;
        let hurt = hull_frac < self.hull;
        self.hull = hull_frac;
        if self.attacker.is_some_and(|t| !exists(t)) {
            self.attacker = None;
        }
        let lost = self.target.is_some_and(|t| !exists(t));
        if lost {
            self.target = None;
        }
        self.wake <= 0.0 || hurt || lost
    }

    /// Run `tree` against `view` and adopt its decision.
    pub fn think(&mut self, tree: &[Priority], view: &View<T>) {
        let mut sit = Situation { view, target: &mut self.target };
        // A validated role always decides; idle briefly if one somehow does not.
        let d = decide(tree, &mut sit);
        self.behaviour = d.map_or(Behaviour::Idle, |d| d.behaviour);
        self.wake = d.map_or(1.0, |d| d.reconsider);
    }
}

/// Cargo a pirate pack demands from a victim, in units.
///
/// Oolite's `behaviourRobTarget`: 1/20 of the victim's hold, scaled up in
/// lawless systems where police are less likely to interfere, rounded up so it
/// is at least 1. Oolite adds a random factor (mean 0.5) and doubles the demand
/// against hopeless odds; this takes the random factor's mean and omits the
/// odds term.
pub fn cargo_demand(hold_capacity: u32, government: u8) -> u32 {
    let lawless = (8.0 - government.min(7) as f32) / 8.0;
    (hold_capacity as f32 / 20.0 * (1.5 + lawless)).ceil().max(1.0) as u32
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

    fn bundled_role(id: &str) -> Vec<Priority> {
        let text = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../../mods/core/ai/roles.ron")).unwrap();
        let roles: Vec<drift_data::AiRoleDef> = ron::from_str(&text).unwrap();
        roles.into_iter().find(|r| r.id == id).unwrap().priorities
    }

    const ENGAGE: f32 = 1_200.0;

    fn view<'a>(
        hull_frac: f32,
        enemies: &'a [(u32, Vec3)],
        suspects: &'a [(u32, Vec3, LegalStatus)],
    ) -> View<'a, u32> {
        View {
            position: Vec3::ZERO,
            hull_frac,
            nerve: 0.35,
            engage_range: ENGAGE,
            enemies,
            suspects,
            attacker: None,
            salvage: &[],
            demands_met: false,
        }
    }

    #[test]
    fn pirate_engages_the_nearest_enemy_in_range() {
        let tree = bundled_role("core:pirate");
        let mut m = Mind::<u32>::default();
        let enemies = [(1, Vec3::new(900.0, 0.0, 0.0)), (2, Vec3::new(300.0, 0.0, 0.0))];
        m.think(&tree, &view(1.0, &enemies, &[]));
        assert_eq!(m.behaviour, Behaviour::DestroyCurrentTarget);
        assert_eq!(m.target, Some(2));
    }

    #[test]
    fn pirate_idles_when_nobody_is_in_range() {
        let tree = bundled_role("core:pirate");
        let mut m = Mind::<u32>::default();
        m.think(&tree, &view(1.0, &[(1, Vec3::X * 5_000.0)], &[]));
        assert_eq!(m.behaviour, Behaviour::Idle);
    }

    #[test]
    fn a_hurt_ship_runs_even_from_a_perfect_firing_position() {
        // Fear comes before geometry: the first entry of both bundled roles.
        for role in ["core:pirate", "core:navy"] {
            let tree = bundled_role(role);
            let mut m = Mind::<u32>::default();
            m.think(&tree, &view(0.2, &[(7, Vec3::X * 10.0)], &[]));
            assert_eq!(m.behaviour, Behaviour::FleeCombat, "{role}");
            assert_eq!(m.target, Some(7), "{role} runs from someone");
        }
    }

    #[test]
    fn police_hunt_fugitives_first_pirates_next_offenders_last() {
        let tree = bundled_role("core:navy");
        let pirate = [(1, Vec3::X * 100.0)];
        let think = |enemies: &[(u32, Vec3)], status| {
            let suspects = [(9, Vec3::X * 800.0, status)];
            let mut m = Mind::<u32>::default();
            m.think(&tree, &view(1.0, enemies, &suspects));
            (m.behaviour, m.target)
        };
        let attack = |t| (Behaviour::DestroyCurrentTarget, Some(t));
        assert_eq!(think(&pirate, LegalStatus::Fugitive), attack(9), "a fugitive outranks a nearer pirate");
        assert_eq!(think(&pirate, LegalStatus::Offender), attack(1), "an offender waits behind pirates");
        assert_eq!(think(&[], LegalStatus::Offender), attack(9), "but is next");
        assert_eq!(think(&[], LegalStatus::Clean), (Behaviour::Idle, None), "a clean pilot is left alone");
    }

    #[test]
    fn attacking_means_engaging_that_target_not_fleeing_it() {
        let tree = bundled_role("core:navy");
        let suspects = [(9, Vec3::X * 100.0, LegalStatus::Fugitive)];
        let mut m = Mind::<u32>::default();
        m.think(&tree, &view(1.0, &[], &suspects));
        assert!(m.attacking(9) && !m.attacking(1));
        m.think(&tree, &view(0.1, &[(1, Vec3::X * 50.0)], &suspects));
        assert!(!m.attacking(1), "running from 1 is not attacking it");
    }

    #[test]
    fn police_ignore_a_fugitive_beyond_engagement_range() {
        let tree = bundled_role("core:navy");
        let suspects = [(9, Vec3::X * (ENGAGE + 1.0), LegalStatus::Fugitive)];
        let mut m = Mind::<u32>::default();
        m.think(&tree, &view(1.0, &[], &suspects));
        assert_eq!(m.behaviour, Behaviour::Idle);
    }

    #[test]
    fn pirates_do_not_care_about_legal_status() {
        let tree = bundled_role("core:pirate");
        let suspects = [(9, Vec3::X * 100.0, LegalStatus::Fugitive)];
        let mut m = Mind::<u32>::default();
        m.think(&tree, &view(1.0, &[], &suspects));
        assert_eq!(m.behaviour, Behaviour::Idle);
    }

    #[test]
    fn pirates_let_a_paying_victim_go_and_take_the_loot() {
        let tree = bundled_role("core:pirate");
        let player = [(1, Vec3::X * 100.0)];
        let canister = [(5, Vec3::X * 300.0)];
        let think = |demands_met, attacker, salvage: &[(u32, Vec3)]| {
            let mut m = Mind::<u32>::default();
            let v = View { attacker, salvage, demands_met, ..view(1.0, &player, &[]) };
            m.think(&tree, &v);
            (m.behaviour, m.target)
        };
        assert_eq!(think(false, None, &canister), (Behaviour::DestroyCurrentTarget, Some(1)), "unpaid: attack");
        assert_eq!(think(true, None, &canister), (Behaviour::CollectSalvage, Some(5)), "paid: loot");
        assert_eq!(think(true, None, &[]), (Behaviour::Idle, None), "paid, nothing to loot: stand off");
        assert_eq!(
            think(true, Some((1, Vec3::X * 100.0)), &canister),
            (Behaviour::DestroyCurrentTarget, Some(1)),
            "paid, then shot at: fight back"
        );
    }

    #[test]
    fn traders_head_for_the_station_and_run_from_whoever_shoots() {
        let tree = bundled_role("core:trader");
        let mut m = Mind::<u32>::default();
        m.think(&tree, &view(1.0, &[], &[]));
        assert_eq!(m.behaviour, Behaviour::DockAtStation);

        let v = View { attacker: Some((3, Vec3::X * 50.0)), ..view(1.0, &[], &[]) };
        m.think(&tree, &v);
        assert_eq!((m.behaviour, m.target), (Behaviour::FleeCombat, Some(3)));
    }

    #[test]
    fn a_hit_forces_a_rethink_and_is_forgotten_in_time() {
        let mut m = Mind::<u32>::default();
        m.due(0.0, 1.0, |_| true);
        m.think(&bundled_role("core:trader"), &view(1.0, &[], &[]));
        assert!(!m.due(1.0, 1.0, |_| true));
        m.attacked_by(3);
        assert!(m.due(0.0, 1.0, |_| true), "a shield hit alone triggers a rethink");
        assert_eq!(m.attacker(), Some(3));
        m.due(ATTACK_MEMORY, 1.0, |_| true);
        assert_eq!(m.attacker(), None, "forgotten after ATTACK_MEMORY");
        m.attacked_by(4);
        m.due(0.0, 1.0, |t| t != 4);
        assert_eq!(m.attacker(), None, "an attacker that no longer exists is dropped");
    }

    #[test]
    fn cargo_demand_follows_oolite_proportions() {
        // A 35 t Cobra: 1/20 of the hold is 1.75 t, scaled by 1.5 to 2.5.
        assert_eq!(cargo_demand(35, 7), 3, "corporate state: 1.75 * 1.625 = 2.8");
        assert_eq!(cargo_demand(35, 0), 5, "anarchy: 1.75 * 2.5 = 4.4");
        assert!(cargo_demand(35, 0) > cargo_demand(35, 7), "lawless pirates ask more");
        assert_eq!(cargo_demand(0, 3), 1, "never zero");
    }

    #[test]
    fn mind_waits_for_its_timer_unless_hit_or_bereft() {
        let tree = bundled_role("core:pirate");
        let mut m = Mind::<u32>::default();
        assert!(m.due(0.0, 1.0, |_| true), "a new mind decides at once");
        m.think(&tree, &view(1.0, &[(1, Vec3::X * 100.0)], &[]));

        assert!(!m.due(1.0, 1.0, |_| true), "1 s into a 5 s reconsider");
        assert!(m.due(0.0, 0.9, |_| true), "damage forces a rethink");
        assert!(!m.due(0.0, 0.9, |_| true), "but only once per hit");
        assert!(m.due(0.0, 0.9, |_| false), "a vanished target forces a rethink");
        assert_eq!(m.target, None);
        assert!(m.due(10.0, 0.9, |_| true), "the timer runs out");
    }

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
        // 90 degrees off the nose, well outside a Cobra's ~350 m turning circle.
        let target = Vec3::new(3_000.0, 0.0, 0.0);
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
