//! In-system flight: Oolite's inertialess model, engine-agnostic.
//!
//! A [`Ship`] always moves along its nose at a scalar speed in `[0, max]`; there
//! is no sideslip and no reverse. The speed chases the throttle setpoint at the
//! hull's thrust, and each rotation axis has a rate that builds toward the
//! stick at twice its maximum per second and decays at 1 rad/s^2 when released.
//! Ported from Oolite's `pollFlightControls` and `ShipEntity` (GPLv2-or-later,
//! (c) Giles C Williams, Jens Ayton and contributors). Units are Oolite's:
//! metres and seconds.
//!
//! Conventions match Bevy's: `-Z` is forward, `+Y` is up. Types are `glam`'s, so
//! the app writes `position`/`rotation` straight onto a `Transform`.

use drift_data::FlightStats;
use glam::{EulerRot, Quat, Vec3};

/// Oolite's `SHIP_THRUST_FACTOR`: speed changes at this times `thrust`, in m/s^2.
pub const THRUST_FACTOR: f32 = 5.0;
/// Rotation rates decay at this many rad/s^2 when the stick is released
/// (Oolite's `ROLL_DAMPING_FACTOR` and siblings).
pub const RATE_DAMPING: f32 = 1.0;

/// How a hull flies.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Handling {
    /// Top speed, m/s.
    pub max_speed: f32,
    /// Rate of speed change, m/s^2.
    pub accel: f32,
    /// Maximum rotation rates, rad/s.
    pub max_roll: f32,
    pub max_pitch: f32,
    pub max_yaw: f32,
}

impl Default for Handling {
    /// The reference hull: Oolite's Cobra Mk III.
    fn default() -> Self {
        Self::from_def(350.0, Some(FlightStats { max_roll: 2.0, max_pitch: 1.0, max_yaw: None, thrust: 32.0 }))
    }
}

impl Handling {
    /// Handling from `ShipDef::max_speed` and its optional `flight` block, with
    /// Oolite's defaults where the block is absent.
    pub fn from_def(max_speed: f64, flight: Option<FlightStats>) -> Self {
        let f = flight.unwrap_or_default();
        Self {
            max_speed: max_speed as f32,
            accel: THRUST_FACTOR * f.thrust,
            max_roll: f.max_roll,
            max_pitch: f.max_pitch,
            max_yaw: f.yaw(),
        }
    }
}

/// A ship's real-time kinematic state.
#[derive(Debug, Clone, Copy)]
pub struct Ship {
    pub position: Vec3,
    pub rotation: Quat,
    /// Forward speed, m/s, in `[0, handling.max_speed]`.
    pub speed: f32,
    /// Current rotation rates, rad/s: `x` pitch, `y` yaw, `z` roll.
    pub rates: Vec3,
    /// Always `forward() * speed`, refreshed by [`Ship::step`].
    pub velocity: Vec3,
    pub handling: Handling,
}

impl Default for Ship {
    fn default() -> Self {
        Self {
            position: Vec3::ZERO,
            rotation: Quat::IDENTITY,
            speed: 0.0,
            rates: Vec3::ZERO,
            velocity: Vec3::ZERO,
            handling: Handling::default(),
        }
    }
}

/// Flight input, each component in `[-1, 1]`.
#[derive(Debug, Clone, Copy, Default)]
pub struct Controls {
    /// Speed setpoint as a fraction of top speed; negative is treated as zero.
    pub thrust: f32,
    /// Nose up (`+1`) / down (`-1`).
    pub pitch: f32,
    /// Nose left (`+1`) / right (`-1`).
    pub yaw: f32,
    /// Roll left (`+1`) / right (`-1`).
    pub roll: f32,
}

/// Move `rate` toward `stick * max`: at `2 * max` per second while the stick is
/// deflected, decaying at [`RATE_DAMPING`] once it is released.
fn slew_rate(rate: f32, stick: f32, max: f32, dt: f32) -> f32 {
    let (target, step) = if stick == 0.0 {
        (0.0, RATE_DAMPING * dt)
    } else {
        (stick.clamp(-1.0, 1.0) * max, 2.0 * max * dt)
    };
    rate + (target - rate).clamp(-step, step)
}

impl Ship {
    /// The ship's forward direction (its nose), a unit vector.
    pub fn forward(&self) -> Vec3 {
        self.rotation * Vec3::NEG_Z
    }

    /// The ship's up direction, a unit vector.
    pub fn up(&self) -> Vec3 {
        self.rotation * Vec3::Y
    }

    /// Current speed, m/s.
    pub fn speed(&self) -> f32 {
        self.speed
    }

    /// Stop dead: no speed, no rotation.
    pub fn halt(&mut self) {
        self.speed = 0.0;
        self.rates = Vec3::ZERO;
        self.velocity = Vec3::ZERO;
    }

    /// Advance by `dt` seconds under `c`.
    pub fn step(&mut self, c: &Controls, dt: f32) {
        let h = self.handling;
        self.rates = Vec3::new(
            slew_rate(self.rates.x, c.pitch, h.max_pitch, dt),
            slew_rate(self.rates.y, c.yaw, h.max_yaw, dt),
            slew_rate(self.rates.z, c.roll, h.max_roll, dt),
        );
        let r = self.rates * dt;
        self.rotation = (self.rotation * Quat::from_euler(EulerRot::YXZ, r.y, r.x, r.z)).normalize();

        let target = c.thrust.clamp(0.0, 1.0) * h.max_speed;
        self.speed += (target - self.speed).clamp(-h.accel * dt, h.accel * dt);
        self.velocity = self.forward() * self.speed;
        self.position += self.velocity * dt;
    }
}

/// A held throttle setpoint in `[0, 1]`: Oolite's speed keys raise and lower it
/// and it stays where it is left.
#[derive(Debug, Clone, Copy, Default)]
pub struct Throttle {
    pub level: f32,
}

impl Throttle {
    /// Advance one frame. `input` is the raw axis (`+1` raise, `-1` lower, `0`
    /// released), `rate` the slew per second.
    pub fn step(&mut self, input: i32, rate: f32, dt: f32) {
        self.level = (self.level + input as f32 * rate * dt).clamp(0.0, 1.0);
    }

    /// Cut to a dead stop (the client's `X` key).
    pub fn stop(&mut self) {
        self.level = 0.0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(s: &mut Ship, c: Controls, seconds: f32) {
        let dt = 1.0 / 60.0;
        for _ in 0..(seconds / dt).round() as usize {
            s.step(&c, dt);
        }
    }

    #[test]
    fn the_reference_hull_is_oolites_cobra() {
        let h = Handling::default();
        assert_eq!((h.max_speed, h.accel), (350.0, 160.0), "350 m/s, thrust 32 x 5");
        assert_eq!((h.max_roll, h.max_pitch, h.max_yaw), (2.0, 1.0, 1.0), "yaw defaults to pitch");
    }

    #[test]
    fn absent_flight_stats_take_oolites_defaults() {
        let h = Handling::from_def(300.0, None);
        assert_eq!((h.accel, h.max_roll, h.max_pitch, h.max_yaw), (75.0, 2.0, 1.0, 1.0));
    }

    #[test]
    fn a_ship_always_flies_along_its_nose() {
        let mut s = Ship::default();
        run(&mut s, Controls { thrust: 1.0, ..Default::default() }, 1.0);
        run(&mut s, Controls { thrust: 1.0, yaw: 1.0, ..Default::default() }, 1.0);
        let along = s.velocity.normalize().dot(s.forward());
        assert!(along > 0.9999, "no sideslip after a turn: {along}");
        assert!((s.velocity.length() - s.speed).abs() < 1e-3);
    }

    #[test]
    fn speed_chases_the_setpoint_at_the_thrust_rate_and_never_reverses() {
        let mut s = Ship::default();
        run(&mut s, Controls { thrust: 1.0, ..Default::default() }, 1.0);
        assert!((s.speed - 160.0).abs() < 1.0, "160 m/s^2 for a Cobra: {}", s.speed);
        run(&mut s, Controls { thrust: 1.0, ..Default::default() }, 5.0);
        assert!((s.speed - 350.0).abs() < 1e-3, "held at top speed: {}", s.speed);
        run(&mut s, Controls { thrust: -1.0, ..Default::default() }, 10.0);
        assert_eq!(s.speed, 0.0, "a negative setpoint stops, it does not reverse");
    }

    #[test]
    fn rotation_rates_build_up_and_decay() {
        let mut s = Ship::default();
        // Pitch builds at 2 x max per second: a Cobra reaches 1 rad/s in 0.5 s.
        run(&mut s, Controls { pitch: 1.0, ..Default::default() }, 0.25);
        assert!((s.rates.x - 0.5).abs() < 0.02, "half way after 0.25 s: {}", s.rates.x);
        run(&mut s, Controls { pitch: 1.0, ..Default::default() }, 1.0);
        assert!((s.rates.x - 1.0).abs() < 1e-4, "capped at max_pitch: {}", s.rates.x);
        // Released, it decays at 1 rad/s^2.
        run(&mut s, Controls::default(), 0.5);
        assert!((s.rates.x - 0.5).abs() < 0.02, "decaying: {}", s.rates.x);
        run(&mut s, Controls::default(), 1.0);
        assert_eq!(s.rates.x, 0.0, "and stops without overshoot");
    }

    #[test]
    fn roll_is_faster_than_pitch_on_a_cobra() {
        let mut s = Ship::default();
        run(&mut s, Controls { roll: 1.0, pitch: 1.0, ..Default::default() }, 2.0);
        assert_eq!((s.rates.z, s.rates.x), (2.0, 1.0));
    }

    #[test]
    fn yaw_turns_the_nose() {
        let mut s = Ship::default();
        run(&mut s, Controls { yaw: 1.0, ..Default::default() }, 1.0);
        let f = s.forward();
        assert!(f.x < -0.1, "positive yaw swings the nose left: {f}");
        assert!((f.length() - 1.0).abs() < 1e-3);
    }

    #[test]
    fn halt_stops_everything() {
        let mut s = Ship::default();
        run(&mut s, Controls { thrust: 1.0, roll: 1.0, ..Default::default() }, 1.0);
        s.halt();
        assert_eq!((s.speed, s.rates, s.velocity), (0.0, Vec3::ZERO, Vec3::ZERO));
    }

    #[test]
    fn throttle_holds_and_clamps_to_zero_and_full() {
        let mut t = Throttle::default();
        t.step(-1, 1.0, 1.0);
        assert_eq!(t.level, 0.0, "no reverse");
        t.step(1, 0.5, 1.0);
        t.step(0, 0.5, 1.0);
        assert_eq!(t.level, 0.5, "held where it was left");
        t.step(1, 1.0, 5.0);
        assert_eq!(t.level, 1.0);
        t.stop();
        assert_eq!(t.level, 0.0);
    }
}
