//! In-system real-time flight, wired to the simulation (M2). The player *is* a
//! trader in the sim: you fly its ship arcade-style around its current star system,
//! the system is populated with the other agents the sim reports docked there, and
//! pressing a number key issues a real `Command::Jump` through the pipeline — the
//! sim moves the trader, and when it arrives the scene rebuilds for the new system.
//!
//! The determinism firewall holds: the sim advances on its own fixed tick and this
//! layer only *reads* it, except to feed validated player commands (jump) back
//! through the pipeline. Your free-flight position is client-side and never enters
//! the sim; the sim only knows which system your trader is docked at.
//!
//! Flight follows Oolite: the ship is inertialess (it always moves along its
//! nose, at a speed between zero and its top speed), and the world is in metres.
//!
//! Controls follow Oolite: **←/→** roll · **↑/↓** pitch · **, / .** yaw · **W/S**
//! throttle (held) · **X** stop · **J** torus drive (free fast
//! cruise, dropped by proximity mass-lock) · **I** fuel injectors (a bought combat
//! boost that burns fuel and works *inside* mass-lock) · **A** fire · **M** launch
//! a homing missile at the locked target · **E** ECM (detonate incoming missiles)
//! · **T** lock / cycle target · **R** clear lock · **Tab** switch weapon · **D**
//! jettison one unit of cargo · **1-9** jump (costs fuel by distance). Attacking the navy makes you wanted, and the
//! police turn on a fugitive. Destroyed pirates spill **cargo canisters** — with a
//! cargo scoop fitted, fly over them to scoop the loot and sell it at a station.
//! Weapons run hot: sustained fire raises the laser **temperature** and an
//! overheated laser cuts out until it cools (watch the `TEMP` gauge).
//!
//! **Docking saves your career**, and the station is where you spend it. `Space`
//! docks; `O` swaps between the **market** (Up/Down select, `[`/`]` quantity, `B`
//! buy, `S` sell) and the **outfitter** (Up/Down select, `B` buy, `V` sell back,
//! `F` fill the tank, `R` rearm). The outfitter stocks only what this system's
//! **tech level** can build, so the beam laser is a reason to fly somewhere rather
//! than a line item: a new pilot has a pulse laser and nothing else, and the cargo
//! scoop, missile rack, cannon, cargo bay, scatter laser, injectors, ECM, docking
//! computer and beam laser are all purchases.
//!
//! Ship **health and handling are data-driven**: hull, shield, top speed and
//! thrust all come from the `ShipDef` the agent flies, so a Python lumbers where a
//! raider darts. A contact scanner sits bottom-left, ship gauges
//! (speed/throttle/hull/shield plus roll and pitch indicators) bottom-right, and a
//! compass to the station bottom-centre; a locked target shows a reticle and a
//! data panel top-right. Lasers hit instantly, as in Oolite, so there is no lead
//! to judge: put the nose on the target. The Pulse is a **gimballed**
//! weapon — it auto-tracks the locked target within a cone — while the Cannon and
//! Scatter are **fixed** and fire straight down the nose. Any **navy** ships in
//! the system spawn as allies and fight the pirates alongside you (teal on the
//! scanner). The station is an Oolite-style rotating Coriolis (cuboctahedron) with
//! a docking slot. Ship hulls are **data-driven**: each agent renders as its own
//! ship type from the `visual` block on its `ShipDef`, so a mod adds a ship's
//! appearance with no client change.
//! Run from the repo root: `cargo run -p drift-flight --features gui`.

use std::f32::consts::{PI, TAU};
use std::path::PathBuf;

use bevy::core_pipeline::bloom::Bloom;
use bevy::ecs::system::SystemParam;
use bevy::prelude::*;
use bevy::render::mesh::{Indices, PrimitiveTopology};
use bevy::render::render_asset::RenderAssetUsages;
use std::collections::HashMap;

use drift_core::{CommodityId, EquipmentId, ShipId, SystemId};
use drift_data::{Behaviour, EquipmentKind, HullModel, HullShape, Priority, ShipVisual};
use drift_economy::{Command, PatrolId, PlayerId, TraderLocation};
use drift_flight::combat::{Faction, Health};
use drift_flight::flight::{Controls, Handling, Ship, Throttle as FlightThrottle};
use drift_flight::nav::{self, LegalStatus, MAX_FUEL};
use drift_flight::ai;
use drift_flight::docking;
use drift_flight::energy::EnergyBank;
use drift_flight::rating;
use drift_flight::save;
use drift_flight::sound;
use drift_flight::weapons::WeaponHeat;
use drift_flight::targeting::{
    cycle, gimbal_aim, home_missile, nearest, radar_contact, ray_hit,
};
use drift_sim::Session;

/// How close a laser ray must pass to a ship's centre to hit it, m (about
/// two-thirds of a Cobra's length).
const LASER_HIT_RADIUS: f32 = 90.0;
/// How long a laser shot stays drawn after it fires, s.
const LASER_SHOW: f32 = 0.08;
/// Drawn thickness of a laser, m: wide enough to read at a few kilometres.
const PLAYER_LASER_WIDTH: f32 = 3.0;
const NPC_LASER_WIDTH: f32 = 3.0;

/// Homing-missile tuning: flight speed (m/s) and turn limit (rad/s) are
/// Oolite's `missile`; warhead damage, proximity fuse (m) and self-destruct
/// lifetime (s, about 22 km of flight) are Drift's.
const MISSILE_SPEED: f32 = 750.0;
const MISSILE_TURN: f32 = 8.0;
const MISSILE_DAMAGE: f32 = 45.0;
const MISSILE_HIT_RADIUS: f32 = 120.0;
const MISSILE_TTL: f32 = 30.0;
/// How close a pirate must be to launch at the player, m.
const MISSILE_LAUNCH_RANGE: f32 = 6_800.0;
/// Launch spacing and ECM cooldown. Missile *capacity* is no longer a constant:
/// it comes from the rack the pilot bought (`Outfit::missile_capacity`).
const MISSILE_COOLDOWN: f32 = 0.6;
const ECM_COOLDOWN: f32 = 2.5;
/// Energy an ECM burst costs. A deliberate bite out of the bank: saving your hide
/// from a missile is paid for in the shields that were about to come back.
const ECM_ENERGY: f32 = 45.0;

/// Torus-drive speed as a multiple of the hull's top speed: Oolite's
/// `HYPERSPEED_FACTOR`. Free, and dropped by mass-lock near any contact.
const TORUS_FACTOR: f32 = 32.0;

/// Speed with the **fuel injectors** lit: Oolite's combat boost, and a separate
/// thing from the (free, mass-locked) torus drive above.
///
/// Injectors work *inside* mass-lock — that is their entire point. They are what
/// lets a pilot close on a fleeing raider or run from a fight they are losing,
/// and they burn fuel from the same tank hyperspace draws on
/// ([`nav::INJECTOR_BURN`]), so using them is a bet against the next jump. A
/// purchase, not standard kit (REVIEW.md 3.2). Oolite's
/// `injector_speed_factor` default: 7 x top speed.
const INJECTOR_FACTOR: f32 = 7.0;

/// How close the player must fly to a cargo canister to scoop it (m, about two
/// Cobra lengths), and how long a canister drifts before it decays.
const SCOOP_RADIUS: f32 = 250.0;
const CARGO_TTL: f32 = 30.0;

/// Contact scanner: on-screen radius (px) and the distance the rim maps to (m,
/// Oolite's `SCANNER_MAX_RANGE`).
const RADAR_RADIUS_PX: f32 = 82.0;
const RADAR_RANGE: f32 = 25_600.0;
/// Size of the pooled radar blip nodes, and how many the scanner can show at once.
const RADAR_BLIP_PX: f32 = 6.0;
const RADAR_BLIPS: usize = 24;

/// The player this client controls.
const PLAYER: PlayerId = PlayerId(0);

/// How far the station sits from the witchpoint you arrive at: the length of the
/// inbound corridor, in metres.
///
/// This is *the* pacing constant of a system visit. On a Cobra's torus drive
/// (32 x 350 m/s) the crossing is about 27 seconds; on engines alone it is about
/// 14 minutes, so, as in Oolite, the torus drive is the way across and a pirate
/// that mass-locks it is the danger. Tune this first after a playtest:
/// everything about the pacing of an arrival follows from it.
const STATION_DISTANCE: f32 = 300_000.0;

/// Where the station sits in each system's local space: straight down the
/// corridor from the witchpoint.
///
/// There is no `DOCK_RANGE` any more. Docking used to be "within 20 units of this
/// point, press Space"; it is now a four-part approach through the rotating slot,
/// judged by [`docking::evaluate`].
const STATION_POS: Vec3 = Vec3::new(0.0, 0.0, -STATION_DISTANCE);

/// The station's render scale. The docking slot is modelled as a child at local
/// `+Z`, so the aperture sits this far out along the station's axis.
const STATION_SCALE: f32 = 217.0;

/// How near the slot a **docking computer** takes over from. It is deliberately
/// generous: the item's whole value is that it removes the skill test
/// (REVIEW.md 3.4), so it should feel like calling ahead, not like a slightly
/// easier version of flying it yourself.
const AUTODOCK_RANGE: f32 = 12_400.0;

/// Seconds between successive collision hits, so grinding along the hull is a
/// series of thumps rather than sixty impacts a second.
const COLLISION_INTERVAL: f32 = 0.6;

/// The knife-fight band, m: inside this an NPC stops closing and starts
/// circling.
///
/// NPCs are flown through `Ship::step` under `ai::steer`, so they close and
/// turn at their own hull's rates (`Handling`), which is what lets a pilot
/// out-fly one rather than merely out-shoot it (REVIEW.md 3.9).
const HOSTILE_ORBIT_RANGE: f32 = 1_100.0;
const ALLY_ORBIT_RANGE: f32 = 1_250.0;
/// How far an NPC will shoot, m: Oolite's pulse laser range.
const HOSTILE_FIRE_RANGE: f32 = 12_500.0;
/// How far ahead a fleeing ship aims, m: far enough that it commits to leaving
/// rather than turning back the moment it is out of the band.
const FLEE_DISTANCE: f32 = 62_000.0;

/// Range at which a hostile — or the station itself — mass-locks the torus drive
/// and drops you back to engine speed.
///
/// Deliberately equal to [`RADAR_RANGE`], so the rule the pilot has to learn is a
/// single legible one: *if there is a contact on your scanner, you cannot torus.*
/// Oolite's mass-lock is the same scanner range.
const MASS_LOCK_RANGE: f32 = RADAR_RANGE;

/// The planet the station keeps station over: a large body just beyond the dock,
/// so the inbound corridor has something to aim at and the station silhouettes
/// against it on the approach.
const PLANET_RADIUS: f32 = 28_000.0;
const PLANET_POS: Vec3 = Vec3::new(0.0, -12_400.0, -STATION_DISTANCE - 80_000.0);

/// How far a hostile will come to meet you, m: its own scanner range, as in
/// Oolite. Beyond this it holds its station in the lane instead of beelining
/// across the whole corridor, which would collapse the gauntlet into one clump.
const ENGAGE_RANGE: f32 = RADAR_RANGE;

/// Which screen a docked pilot is looking at.
#[derive(Resource, Clone, Copy, PartialEq, Eq, Default)]
enum Screen {
    /// The commodity market.
    #[default]
    Market,
    /// The outfitter: the equipment ladder, fuel, and ordnance (REVIEW.md 3.2).
    Outfitter,
}

/// Cockpit interaction state: whether the player is docked at the station, and the
/// market cursor / trade quantity used while docked.
#[derive(Resource)]
struct Cockpit {
    docked: bool,
    cursor: usize,
    qty: u32,
    /// Which docked screen is up, and the outfitter's own cursor (kept separate
    /// so switching screens does not scramble the other one's selection).
    screen: Screen,
    outfit_cursor: usize,
}

/// What the player's ship can actually *do*, resolved from the equipment fitted
/// to their trader in the simulation.
///
/// Every capability here used to be free at tick zero: all four weapons cycled
/// with `Tab`, missiles and ECM on the hull, canisters scoopable by anyone
/// (REVIEW.md 3.2). Now each is a purchase, and this is the cockpit's cached view
/// of which ones have been made. Rebuilt each frame from the sim by
/// [`sync_outfit`], so it cannot drift from what was paid for.
#[derive(Resource, Default)]
struct Outfit {
    /// Which weapon mounts are fitted. Mount 0 — the pulse laser — is standard on
    /// every hull and always true.
    weapons: [bool; WEAPONS.len()],
    ecm: bool,
    /// Missiles the fitted rack can hold; 0 with no rack.
    missile_capacity: u32,
    cargo_scoop: bool,
    injectors: bool,
    docking_computer: bool,
}

impl Outfit {
    /// The mounts the player may cycle to, lowest first. Never empty: mount 0 is
    /// always fitted.
    fn mounts(&self) -> impl Iterator<Item = usize> + '_ {
        (0..WEAPONS.len()).filter(|i| self.weapons[*i])
    }
}

/// The in-process simulation.
#[derive(Resource)]
struct Sim(Session);

/// Which trader the player flies, and the system it is currently in.
#[derive(Resource)]
struct PlayerState {
    trader: drift_economy::TraderId,
    /// Current docked system, or `None` while jumping between systems.
    system: Option<SystemId>,
    /// The system last rendered, to detect arrival at a new one.
    rendered: Option<SystemId>,
}


#[derive(Component)]
struct PlayerShip;
#[derive(Component)]
struct Flight(Ship);
#[derive(Component)]
struct ChaseCamera;

/// Debug: `DRIFT_PIRATES=n` spawns `n` practice pirates near the witchpoint of
/// every system. They are local-only: the sim does not know them, so a kill pays
/// no bounty, drops no loot, and does not count toward the rating.
#[derive(Resource)]
struct PracticePirates(u32);

/// Marks a practice pirate (see [`PracticePirates`]).
#[derive(Component)]
struct Practice;

/// A speck of space dust, kept inside a cube around the camera by [`space_dust`].
#[derive(Component)]
struct Dust;

/// Number of dust specks, the half-width (m) of the cube they fill around the
/// camera, and each speck's radius (m).
const DUST_COUNT: usize = 400;
const DUST_HALF_EXTENT: f32 = 2_000.0;
const DUST_RADIUS: f32 = 1.0;
#[derive(Component)]
struct Hud;
/// A sim trader flown as unarmed traffic in the current system, tagged with
/// its sim id. Local only: a kill or a docking never reaches the sim.
#[derive(Component)]
struct Civilian(drift_economy::TraderId);
/// A body that slowly spins about `+Y` for a sense of life (e.g. a planet).
#[derive(Component)]
struct Spin(f32);
/// A Coriolis station: rolls about its docking axis (`+Z`, facing the player),
/// the way Oolite's stations rotate.
#[derive(Component)]
struct StationSpin(f32);
/// Hull/shield of a combatant (player or hostile).
#[derive(Component)]
struct Combat(Health);
/// The hull fraction at which this ship loses its nerve and runs, derived from
/// the hull it flies (see [`ai::flee_threshold`]).
#[derive(Component)]
struct Nerve(f32);

/// An NPC's current priority-tree decision (see [`ai::Mind`]).
#[derive(Component, Default)]
struct Brain(ai::Mind<Entity>);

/// The priority trees NPCs fly, resolved from content at startup.
#[derive(Resource)]
struct AiRoles {
    pirate: Vec<Priority>,
    navy: Vec<Priority>,
    trader: Vec<Priority>,
}

/// Cargo jettisoned in this system, against the pirates' [`ai::cargo_demand`].
#[derive(Resource, Default)]
struct Tribute {
    /// Units dumped since arriving in this system.
    paid: u32,
    /// What the pack here demands, recomputed each frame.
    demand: u32,
    /// Seconds until the next jettison is allowed.
    cooldown: f32,
}

/// A hostile pirate flying real-time combat against the player, tagged with the
/// sim patrol it stands in for (so a kill can be reported back).
#[derive(Component)]
struct Hostile(PatrolId);

/// A friendly navy ship that fights on the player's side, spawned from the navy
/// patrols the sim reports in the current system.
#[derive(Component)]
struct Ally(PatrolId);
/// A weapon's cooldown timer (seconds until it can fire again).
#[derive(Component)]
struct FireCooldown(f32);
/// An instant-hit laser shot: resolved against the ships on its ray the frame
/// it fires, then drawn for [`LASER_SHOW`] seconds.
#[derive(Component)]
struct Laser {
    origin: Vec3,
    /// Unit direction.
    dir: Vec3,
    range: f32,
    damage: f32,
    /// Drawn thickness, m.
    width: f32,
    /// Who fired it; see [`Faction::hits`].
    faction: Faction,
    /// The ship that fired it, so the victim knows whom to answer.
    shooter: Entity,
    /// Seconds left on screen; `None` until resolved.
    shown: Option<f32>,
}

/// A homing missile in flight, tracking a specific `target` entity.
#[derive(Component)]
struct Missile {
    /// The entity this missile is chasing (a hostile for a player missile, or the
    /// player for a hostile missile).
    target: Entity,
    /// Current velocity (constant speed, steered by the homing system).
    vel: Vec3,
    /// `0` = friendly (fired by the player), `1` = hostile. ECM clears the other
    /// side's missiles.
    faction: u8,
    /// The ship that fired it.
    shooter: Entity,
    /// Self-destruct timer.
    ttl: f32,
}

/// A hostile's missile launcher: seconds until it can fire its next missile at the
/// player. Staggered per ship so a wing doesn't volley in unison.
#[derive(Component)]
struct MissileBay(f32);

/// A drifting cargo canister (loot from a kill). Fly over it to scoop it into the
/// hold via [`Command::ScoopCargo`].
#[derive(Component)]
struct Cargo {
    commodity: CommodityId,
    qty: u32,
    /// Drift velocity (bleeds off), so wreckage scatters a little.
    vel: Vec3,
    /// Decay timer.
    ttl: f32,
}

/// Shared cargo-canister assets (a small tumbling crate).
#[derive(Resource)]
struct CargoAssets {
    mesh: Handle<Mesh>,
    material: Handle<StandardMaterial>,
}

/// The player's missile stores and launch cooldown.
#[derive(Resource)]
struct PlayerMissile {
    ammo: u32,
    cooldown: f32,
}

/// Fuel in the tank (light-year units), spent by hyperspace jumps and the
/// injectors, refilled on docking.
#[derive(Resource)]
struct Fuel(f32);

/// A one-line HUD message and its seconds left, for actions the game refuses.
#[derive(Resource, Default)]
struct Notice {
    text: String,
    ttl: f32,
}

impl Notice {
    fn set(&mut self, text: impl Into<String>) {
        self.text = text.into();
        self.ttl = 4.0;
    }
}

/// A hyperspace jump queued into the sim but not yet resolved.
///
/// Fuel is charged only once the sim *confirms* the jump. Debiting at key-press
/// time spends fuel on a jump the world may still reject (an unreachable
/// destination, a trader that is not docked), leaving the pilot short for a jump
/// they never made.
#[derive(Resource, Default)]
struct PendingJump(Option<QueuedJump>);

/// The origin system, the fuel the jump will cost, and the tick it was queued on
/// — enough to tell "the sim moved us" from "the sim refused" one tick later.
struct QueuedJump {
    from: SystemId,
    cost: f32,
    queued_at: u64,
}

/// How close a navy ship has to be to run a scan, and how long it takes.
const SCAN_RANGE: f32 = 6_800.0;
const SCAN_TIME: f32 = 3.0;
/// Bounty added for being caught with contraband. Above `FUGITIVE_BOUNTY`, so one
/// seizure makes you hunted — smuggling is a decision, not a fine.
const SMUGGLING_BOUNTY: u32 = 60;
/// Government (0-7) at or below which nobody bothers scanning. Anarchies and the
/// loosely-governed frontier are exactly where the contraband is traded.
const SCAN_MIN_GOVERNMENT: u8 = 2;

/// A police scan in progress: how long a navy ship has been alongside, and what
/// the last completed scan found (for the HUD).
#[derive(Resource, Default)]
struct Scan {
    progress: f32,
    /// Seconds left on the HUD message from the last completed scan.
    message: f32,
    found: bool,
}

/// The player's rap sheet: the bounty on their head. Attacking clean ships (the
/// navy) raises it; it drives the [`LegalStatus`] the navy reacts to.
#[derive(Resource, Default)]
struct Rap {
    bounty: u32,
}

impl Rap {
    fn status(&self) -> LegalStatus {
        nav::legal_status(self.bounty)
    }
}

/// ECM (electronic counter-measures) cooldown: seconds until it can fire again.
#[derive(Resource, Default)]
struct Ecm {
    cooldown: f32,
    /// A brief flash timer when ECM discharges, for the HUD.
    flash: f32,
}

/// Shared missile assets: a missile mesh and per-faction materials.
#[derive(Resource)]
struct MissileAssets {
    mesh: Handle<Mesh>,
    player: Handle<StandardMaterial>,
    enemy: Handle<StandardMaterial>,
}

/// Which system's hostiles and allies are currently spawned (each rebuilt on
/// jump, tracked separately so a spawn pass for one does not shadow the other).
#[derive(Resource)]
struct Arena {
    last: Option<SystemId>,
    allies_last: Option<SystemId>,
    traders_last: Option<SystemId>,
}

/// Shared assets for laser shots: a unit bar along `+Z`, one material per
/// player weapon, and the hostile and navy materials.
#[derive(Resource)]
struct LaserAssets {
    mesh: Handle<Mesh>,
    player: [Handle<StandardMaterial>; WEAPONS.len()],
    enemy: Handle<StandardMaterial>,
    /// Navy teal, distinct from the player's.
    ally: Handle<StandardMaterial>,
}

/// A player weapon type.
struct Weapon {
    name: &'static str,
    damage: f32,
    cooldown: f32,
    /// Reach of the ray, m (Oolite's laser ranges).
    range: f32,
    /// Rays fired per shot (a spread when > 1).
    rays: u8,
    /// Angular spread between rays (radians).
    spread: f32,
    /// A heavy weapon: a thicker ray and the cannon sound.
    big: bool,
    /// Gimbal half-angle (radians): if set, the weapon auto-tracks a locked target
    /// within this cone of the nose (Elite-style gimballed mount). `None` is a
    /// fixed weapon that always fires straight ahead.
    gimbal: Option<f32>,
    /// Laser heat added per shot, as a fraction of the overheat limit. See
    /// [`WeaponHeat`].
    heat: f32,
    /// Energy drawn from the ship's one bank per shot. This is what puts the
    /// trigger in competition with the shields (REVIEW.md 3.8): roughly
    /// proportional to damage, so the heavy weapons are the ones that cost you
    /// your recovery.
    energy: f32,
}

/// The player's selectable weapons, all instant-hit lasers: a **gimballed**
/// pulse (weak, forgiving, runs cool), a heavy fixed cannon (high damage, runs
/// hot), a fixed three-ray scatter, and a **beam laser** that, as in Oolite,
/// repeats every 0.1 s (melts a target but overheats fast).
const WEAPONS: [Weapon; 4] = [
    Weapon { name: "PULSE",   damage: 8.0,  cooldown: 0.18, range: 12_500.0, rays: 1, spread: 0.0,  big: false, gimbal: Some(0.22), heat: 0.05,  energy: 2.0 },
    Weapon { name: "CANNON",  damage: 26.0, cooldown: 0.70, range: 12_500.0, rays: 1, spread: 0.0,  big: true,  gimbal: None,       heat: 0.16,  energy: 7.0 },
    Weapon { name: "SCATTER", damage: 6.0,  cooldown: 0.50, range: 12_500.0, rays: 3, spread: 0.04, big: false, gimbal: None,       heat: 0.12,  energy: 5.5 },
    Weapon { name: "BEAM",    damage: 6.0,  cooldown: 0.10, range: 15_000.0, rays: 1, spread: 0.0,  big: false, gimbal: None,       heat: 0.055, energy: 2.2 },
];

/// Laser cooling rate (heat fraction dissipated per second).
const LASER_COOL_RATE: f32 = 0.32;

/// The player's selected weapon (index into [`WEAPONS`]).
#[derive(Resource)]
struct PlayerWeapon(usize);

/// The player laser's temperature / overheat state (Oolite laser temperature).
#[derive(Resource, Default)]
struct LaserHeat(WeaponHeat);


/// Held throttle setpoint (Elite-style set-and-hold): `W`/`S` slew it, `X` cuts to
/// a dead stop, and the flight model thrusts to hold it. Wraps the tested
/// [`drift_flight::flight::Throttle`], which carries the zero-detent behaviour.
#[derive(Resource, Default)]
struct Throttle(FlightThrottle);

/// The player's current attitude input (`roll`/`pitch` in `[-1, 1]`), published by
/// `fly` for the HUD's roll and pitch indicators to read.
#[derive(Resource, Default)]
struct FlightInput {
    /// Whether the torus drive is engaged this frame.
    torus: bool,
    /// Whether a hostile or the station is inside [`MASS_LOCK_RANGE`], which
    /// forbids the torus drive.
    mass_locked: bool,
    /// Whether the fuel injectors are burning this frame.
    injectors: bool,
    roll: f32,
    pitch: f32,
}

/// The currently locked hostile (its entity), or `None`. Cycled with `T`, cleared
/// when it dies or with `R`.
#[derive(Resource, Default)]
struct LockedTarget(Option<Entity>);

/// Read-model of the locked target for the HUD and gunnery aids, refreshed each
/// frame by [`targeting`] so the text HUD does not re-query the world.
#[derive(Resource, Default)]
struct LockInfo {
    locked: bool,
    range: f32,
    /// Closing speed along the line of sight: `+` closing, `-` opening.
    closing: f32,
    /// Target hull and shield as gauge fractions in `[0, 1]`.
    hull_frac: f32,
    shield_frac: f32,
    /// Whether the target is within the selected weapon's range.
    in_range: bool,
    /// Whether a shot straight down the nose would hit the target.
    on_target: bool,
    /// Unit direction to the target, for a gimballed weapon to track.
    aim: Option<Vec3>,
    /// Whether the selected weapon is gimballed and the target is inside its arc.
    gimbal_locked: bool,
}


/// The bracket drawn on the locked target itself.
#[derive(Component)]
struct TargetReticle;

/// Root UI node of the contact scanner.
#[derive(Component)]
struct RadarRoot;

/// One pooled blip on the scanner, repositioned/recoloured each frame.
#[derive(Component)]
struct RadarBlip;

// --- HUD gauge markers (the fill node of each bar, width driven each frame) ---
#[derive(Component)]
struct SpeedFill;
#[derive(Component)]
struct ThrottleFill;
#[derive(Component)]
struct HullFill;
#[derive(Component)]
struct ShieldFill;
#[derive(Component)]
struct FuelFill;
#[derive(Component)]
struct TempFill;
/// The one energy bank's gauge — the most important bar on the panel now that
/// shields, lasers and ECM all draw on it (REVIEW.md 3.8).
#[derive(Component)]
struct EnergyFill;
/// The locked-target panel root (shown only when a target is locked).
#[derive(Component)]
struct TargetPanel;
#[derive(Component)]
struct TargetText;
#[derive(Component)]
struct TargetHullFill;
#[derive(Component)]
struct TargetShieldFill;
/// The sliding knob of a centre-zero indicator (roll or pitch); its horizontal
/// position tracks the attitude input.
#[derive(Component)]
struct RollKnob;
#[derive(Component)]
struct PitchKnob;
/// The moving blip on the compass disc, pointing toward the station.
#[derive(Component)]
struct CompassDot;

/// A short-lived explosion flash that grows and vanishes.
#[derive(Component)]
struct Explosion {
    age: f32,
    max: f32,
}

/// A flying explosion fragment.
#[derive(Component)]
struct Fragment {
    vel: Vec3,
    ttl: f32,
}

/// Explosion visuals (created once).
#[derive(Resource)]
struct ExplosionAssets {
    flash_mesh: Handle<Mesh>,
    flash_mat: Handle<StandardMaterial>,
    frag_mesh: Handle<Mesh>,
    frag_mat: Handle<StandardMaterial>,
}
/// The full-screen flash shown while jumping between systems.
#[derive(Component)]
struct TransitVeil;

/// Handles to the per-system scenery re-flavoured on each jump.
#[derive(Resource)]
struct Scenery {
    star: Entity,
    planet: Entity,
    last: Option<SystemId>,
}

fn main() {
    let boot = start_session();
    App::new()
        .add_plugins(DefaultPlugins)
        .insert_resource(Sim(boot.session))
        .insert_resource(boot.roles)
        .insert_resource(boot.context)
        .insert_resource(SaveRequest::default())
        .insert_resource(Approach::default())
        .insert_resource(Scan::default())
        .insert_resource(PlayerWeapon(boot.pilot.weapon.min(WEAPONS.len() - 1)))
        .insert_resource(Fuel(boot.pilot.fuel))
        .insert_resource(PlayerMissile { ammo: boot.pilot.missiles, cooldown: 0.0 })
        .insert_resource(Rap { bounty: boot.pilot.bounty })
        .insert_resource(CombatRating(rating::Rating::new(boot.pilot.kills)))
        .insert_resource(boot.player)
        .insert_resource(Cockpit {
            docked: false,
            cursor: 0,
            qty: 5,
            screen: Screen::default(),
            outfit_cursor: 0,
        })
        .insert_resource(Outfit::default())
        .insert_resource(Arena { last: None, allies_last: None, traders_last: None })
        .insert_resource(Tribute::default())
        .insert_resource(LaserHeat::default())
        .insert_resource(Throttle::default())
        .insert_resource(FlightInput::default())
        .insert_resource(Ecm::default())
        .insert_resource(PendingJump::default())
        .insert_resource(Notice::default())
        .insert_resource(PracticePirates(
            std::env::var("DRIFT_PIRATES").ok().and_then(|v| v.parse().ok()).unwrap_or(0),
        ))
        .insert_resource(LockedTarget::default())
        .insert_resource(LockInfo::default())
        .insert_resource(ClearColor(Color::srgb(0.01, 0.01, 0.03)))
        .insert_resource(AmbientLight { brightness: 120.0, ..default() })
        // Advance the sim a few times a second, independent of the render rate.
        .insert_resource(Time::<Fixed>::from_hz(10.0))
        .add_systems(Startup, setup)
        .add_systems(FixedUpdate, advance_sim)
        .add_systems(
            Update,
            // Nested chains: Bevy's chained-tuple impls top out at sixteen
            // elements, so the frame is grouped into four ordered sub-chains,
            // themselves chained — cockpit and sim sync, then combat, then flight
            // and world motion, then the instruments.
            (
                (
                    dock_input,
                    station_collision,
                    autosave,
                    trade_input,
                    outfitter_input,
                    jump_input,
                    sync_system,
                    sync_outfit,
                    police_scan,
                    manage_hostiles,
                    manage_allies,
                    manage_traders,
                )
                    .chain(),
                (
                    switch_weapon,
                    cool_laser,
                    player_fire,
                    fire_missile,
                    hostile_ai,
                    ally_ai,
                    trader_ai,
                    enemy_missiles,
                    ecm,
                    missile_homing,
                    laser_hits,
                    regen_shields,
                    cull_dead,
                )
                    .chain(),
                (
                    throttle_input,
                    animate_flashes,
                    animate_fragments,
                    fly,
                    engine_throttle,
                    follow_camera,
                    space_dust,
                    apply_flavour,
                    spin,
                    spin_station,
                    transit_veil,
                    targeting,
                    jettison,
                    move_cargo,
                    scoop_cargo,
                )
                    .chain(),
                // The instrument panel, last: everything it reads has settled.
                (
                    update_hud,
                    update_radar,
                    update_gauges,
                    update_energy_gauge,
                    update_indicators,
                )
                    .chain(),
            )
                .chain(),
        )
        .run();
}

/// Load content, spawn a player-owned trader at Lave through the command pipeline,
/// and return the session plus the tracked player state.
fn start_session() -> Boot {
    let args: Vec<String> = std::env::args().collect();
    let scenario = args.get(1).map_or("scenarios/equilibrium.ron", String::as_str).to_string();
    let mods = args.get(2).map_or("mods", String::as_str).to_string();

    // A career resumes if one is on disk and it was played against this content;
    // otherwise this is a first flight. A save that does not belong to this run is
    // reported and set aside, never forced into the world (see `save::SaveGame`).
    let path = save::save_path();
    let existing = match save::read(&path) {
        Ok(found) => found,
        Err(e) => {
            eprintln!("warning: could not read save {}: {e}. Starting a new career.", path.display());
            None
        }
    };

    // The seed is the scenario's own unless `DRIFT_SEED` overrides it — a fresh
    // career is reproducible from content, not from a constant buried in the code.
    let fresh_seed = std::env::var("DRIFT_SEED").ok().and_then(|v| v.parse::<u64>().ok());
    let seed = existing.as_ref().map(|s| s.header.seed).or(fresh_seed);

    // Load registry and scenario separately (rather than via `Session::load`) so
    // the seed actually used is known here and can be written into the save
    // header — a resumed career must rebuild the world with the *same* seed.
    let scn = drift_sim::load_scenario(&PathBuf::from(&scenario))
        .unwrap_or_else(|e| panic!("failed to load scenario '{scenario}': {e} (run from repo root)"));
    let registry = drift_sim::load_registry(&PathBuf::from(&mods))
        .unwrap_or_else(|e| panic!("failed to load mods '{mods}': {e} (run from repo root)"));
    let seed = seed.unwrap_or(scn.seed);
    let content_hash = registry.content_hash();
    let mut session = Session::new(registry, &scn, seed)
        .unwrap_or_else(|e| panic!("failed to build a session from '{scenario}': {e}"));

    // Does the save on disk belong to this run?
    let resume = existing.and_then(|save| match save.check(content_hash, &scenario) {
        Ok(()) => Some(save),
        Err(why) => {
            eprintln!("save at {} not used: {why}. Starting a new career.", path.display());
            None
        }
    });

    let (player, pilot, seed) = match resume {
        Some(save) => {
            let seed = save.header.seed;
            let trader = drift_economy::TraderId(save.pilot.trader);
            session
                .load_state(save.world)
                .unwrap_or_else(|e| panic!("saved galaxy does not fit this content: {e}"));
            let system = session
                .world()
                .traders()
                .iter()
                .find(|t| t.id == trader)
                .and_then(|t| match t.location {
                    TraderLocation::Docked(s) => Some(s),
                    _ => None,
                });
            println!("resumed career from {} (tick {})", path.display(), session.world().tick_count().get());
            (PlayerState { trader, system, rendered: None }, save.pilot, seed)
        }
        None => {
            let (ship, start) = {
                let reg = session.world().registry();
                (
                    reg.ship_id("core:cobra_mk3").expect("core:cobra_mk3 ship"),
                    reg.system_id("core:lave").expect("core:lave system"),
                )
            };
            session.queue_command(Command::Spawn { player: PLAYER, ship, at: start, capital: 5000 });
            session.world_mut().tick();
            let trader = session
                .world()
                .traders()
                .iter()
                .find(|t| t.is_player())
                .expect("player trader present after spawn")
                .id;
            // A new career flies a bare Cobra: a full tank, a pulse laser, and
            // nothing else. Every other capability is on the ladder now.
            let pilot = save::Pilot {
                trader: trader.0,
                fuel: MAX_FUEL,
                missiles: 0,
                bounty: 0,
                weapon: 0,
                kills: 0,
            };
            (PlayerState { trader, system: Some(start), rendered: None }, pilot, seed)
        }
    };

    let context = SaveContext {
        path,
        header: save::SaveHeader { version: save::SAVE_VERSION, content_hash, scenario, seed },
    };
    let roles = {
        let reg = session.world().registry();
        let tree = |id: &str| reg.ai_role(id).unwrap_or_else(|| panic!("{id} ai role")).priorities.clone();
        AiRoles { pirate: tree("core:pirate"), navy: tree("core:navy"), trader: tree("core:trader") }
    };
    Boot { session, roles, player, pilot, context }
}

/// Everything `main` needs to build the app: the loaded simulation, which trader
/// the player flies, the cockpit state (fresh or resumed), and where to save.
struct Boot {
    session: Session,
    roles: AiRoles,
    player: PlayerState,
    pilot: save::Pilot,
    context: SaveContext,
}

/// Where this career is saved and what it is bound to. Written on every dock.
#[derive(Resource)]
struct SaveContext {
    path: PathBuf,
    header: save::SaveHeader,
}

/// Set when the player has just docked, so the autosave runs once per arrival
/// rather than every frame the market screen is open.
#[derive(Resource, Default)]
struct SaveRequest(bool);

/// The player's single energy bank: shields, lasers and ECM all draw on it
/// (REVIEW.md 3.8).
#[derive(Resource)]
struct Energy(EnergyBank);

/// The pilot's lifetime combat record — Elite's one score (REVIEW.md 3.3).
#[derive(Resource, Default)]
struct CombatRating(rating::Rating);

/// The live state of the player's docking approach, published for the HUD so it
/// can talk them in (see [`docking::Verdict`]).
#[derive(Resource, Default)]
struct Approach {
    verdict: Option<docking::Verdict>,
    /// Time until the station can hurt the ship again.
    hit_cooldown: f32,
}

/// The station's docking slot in world space, as it is right now — it moves,
/// because the station rolls about its docking axis.
fn station_slot(tf: &Transform) -> docking::Slot {
    docking::Slot {
        // The slot mesh is a child at local `+Z`, so the parent's scale puts the
        // aperture this far out along the axis.
        position: tf.translation + tf.rotation * (Vec3::Z * STATION_SCALE),
        axis: tf.rotation * Vec3::Z,
        // The aperture is a letterbox lying along the station's local X, so a ship
        // is lined up when its own up matches the station's local Y.
        up: tf.rotation * Vec3::Y,
    }
}

/// Write the career to disk. Called on docking — Elite's save point, and the only
/// moment the player's position is unambiguous (stationary, in a known system,
/// with the cockpit state settled).
///
/// A failed write is reported and the game continues: losing the frame rate to a
/// full-screen error, or worse panicking, would cost the player the session they
/// were trying to keep.
#[allow(clippy::too_many_arguments)]
fn autosave(
    mut request: ResMut<SaveRequest>,
    context: Res<SaveContext>,
    sim: Res<Sim>,
    player: Res<PlayerState>,
    fuel: Res<Fuel>,
    missiles: Res<PlayerMissile>,
    rap: Res<Rap>,
    weapon: Res<PlayerWeapon>,
    rating: Res<CombatRating>,
) {
    if !request.0 {
        return;
    }
    request.0 = false;
    let save = save::SaveGame {
        header: context.header.clone(),
        world: sim.0.save_state(),
        pilot: save::Pilot {
            trader: player.trader.0,
            fuel: fuel.0,
            missiles: missiles.ammo,
            bounty: rap.bounty,
            weapon: weapon.0,
            kills: rating.0.kills,
        },
    };
    if let Err(e) = save::write(&context.path, &save) {
        eprintln!("warning: could not write save {}: {e}", context.path.display());
    }
}

fn setup(
    mut commands: Commands,
    sim: Res<Sim>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    mut audio: ResMut<Assets<AudioSource>>,
) {
    commands.insert_resource(build_sfx(&mut audio));
    // Data-driven ship visuals: one mesh + tinted material per ship that declares
    // a `visual`, built from the registry, plus a generic fallback.
    let mut ship_mat = |c: [f32; 3]| {
        materials.add(StandardMaterial {
            base_color: Color::srgb(c[0], c[1], c[2]),
            // Metallic, fairly glossy hull that catches the star's light and keeps
            // a faint self-glow so ships read against deep space.
            emissive: LinearRgba::rgb(c[0] * 0.08, c[1] * 0.08, c[2] * 0.08),
            metallic: 0.7,
            perceptual_roughness: 0.35,
            reflectance: 0.5,
            ..default()
        })
    };
    let mut by_ship: HashMap<ShipId, (Handle<Mesh>, Handle<StandardMaterial>)> = HashMap::new();
    let mut glows: HashMap<ShipId, Vec<Transform>> = HashMap::new();
    let player_ship = {
        let reg = sim.0.world().registry();
        for i in 0..reg.ship_count() {
            let id = ShipId(i as u32);
            if let Some(v) = &reg.ship(id).visual {
                // Linking guarantees a named model exists.
                let model = v.model.as_deref().and_then(|m| reg.model(m));
                let mesh = model.map_or_else(|| build_hull(v), model_mesh);
                by_ship.insert(id, (meshes.add(mesh), ship_mat(v.color)));
                glows.insert(id, model.map_or_else(|| vec![engine_glow(Some(v))], nozzle_glows));
            }
        }
        sim.0
            .world()
            .traders()
            .iter()
            .find(|t| t.is_player())
            .map(|t| t.ship)
    };
    let ship_visuals = ShipVisuals {
        by_ship,
        fallback: (
            meshes.add(dart_hull(68.0, 43.0, 31.0, 12.0, 9.0, 6.0)),
            ship_mat([0.72, 0.72, 0.75]),
        ),
        glows,
        engine_mesh: meshes.add(Sphere::new(1.0)),
        engine_mat: materials.add(StandardMaterial {
            base_color: Color::srgb(1.0, 0.6, 0.25),
            emissive: LinearRgba::rgb(3.5, 1.4, 0.35),
            unlit: true,
            ..default()
        }),
    };

    // Player ship: its own hull from the ship data (a Cobra Mk III), nose along -Z.
    let (player_mesh, player_mat) = player_ship
        .map(|s| ship_visuals.get(s))
        .unwrap_or_else(|| ship_visuals.fallback.clone());
    // The player's own material, because `engine_throttle` dims it with speed.
    let engine = materials.add(StandardMaterial {
        base_color: Color::srgb(1.0, 0.6, 0.2),
        emissive: PLAYER_ENGINE_EMISSIVE,
        unlit: true,
        ..default()
    });
    let player_glows = player_ship.map_or_else(|| vec![engine_glow(None)], |s| ship_visuals.glow(s));
    // The player flies a real hull too: its health and handling come from the same
    // `ShipDef` as everyone else's, so trading up to a Python is felt in the
    // cockpit and not only in the cargo manifest.
    let (player_hp, player_handling) = player_ship
        .map(|s| ship_stats(sim.0.world().registry(), s))
        .unwrap_or_else(|| (Health::new(120.0, 60.0, 2.5), Handling::default()));
    // The one bank, sized by the same hull. Inserted here rather than in `main`
    // because it needs the registry.
    commands.insert_resource(Energy(
        player_ship
            .map(|s| {
                let def = sim.0.world().registry().ship(s);
                EnergyBank::from_stats(def.hull, def.combat.map_or(0, |c| c.shield))
            })
            .unwrap_or_else(|| EnergyBank::from_stats(100, 50)),
    ));
    commands
        .spawn((
            PlayerShip,
            Flight(Ship { handling: player_handling, ..default() }),
            Combat(player_hp),
            FireCooldown(0.0),
            Transform::default(),
            Visibility::default(),
        ))
        .with_children(|ship| {
            // Player hull (nose already along -Z, so no reorientation).
            ship.spawn((
                Mesh3d(player_mesh),
                MeshMaterial3d(player_mat),
                Transform::default(),
            ));
            // Engine glows at the tail (+Z is aft), scaled by `engine_throttle`.
            for glow in player_glows {
                ship.spawn((
                    Mesh3d(ship_visuals.engine_mesh.clone()),
                    MeshMaterial3d(engine.clone()),
                    glow,
                    EngineGlow(glow.scale),
                ));
            }
        });

    // HDR camera with bloom, so emissive things (star, engines, beacons) glow.
    commands.spawn((
        Camera3d::default(),
        Camera { hdr: true, ..default() },
        Bloom::NATURAL,
        // The far plane sits past the backdrop stars. `near` is raised to keep
        // depth precision over that range; the chase camera sits ~465 m back.
        Projection::from(PerspectiveProjection {
            near: 10.0,
            far: 12_000_000.0,
            ..default()
        }),
        Transform::from_xyz(0.0, 124.0, 496.0).looking_at(Vec3::ZERO, Vec3::Y),
        ChaseCamera,
    ));

    // A star ahead (with its light) and a reference planet — colours/scale are
    // re-flavoured per system on arrival (see `apply_flavour`).
    // Both are backdrop for a 300 km corridor, so they sit far beyond the
    // station and are sized to read at that distance.
    let star_pos = Vec3::new(0.0, 0.0, -2_800_000.0);
    let star = commands
        .spawn((
            Mesh3d(meshes.add(Sphere::new(80_000.0))),
            MeshMaterial3d(materials.add(StandardMaterial {
                base_color: Color::srgb(1.0, 0.85, 0.4),
                emissive: LinearRgba::rgb(3.0, 2.4, 1.0),
                ..default()
            })),
            Transform::from_translation(star_pos),
        ))
        .id();
    commands.spawn((
        DirectionalLight { illuminance: 15_000.0, shadows_enabled: false, ..default() },
        Transform::from_translation(-star_pos).looking_at(Vec3::ZERO, Vec3::Y),
    ));
    let planet = commands
        .spawn((
            Mesh3d(meshes.add(Sphere::new(PLANET_RADIUS))),
            MeshMaterial3d(materials.add(StandardMaterial {
                base_color: Color::srgb(0.3, 0.45, 0.7),
                ..default()
            })),
            Transform::from_translation(PLANET_POS),
            Spin(0.01),
        ))
        .id();
    commands.insert_resource(Scenery { star, planet, last: None });

    // The station you dock at to trade — a slowly-rotating Coriolis cuboctahedron
    // with a dark docking slot on the face toward you (+Z). Fly up to it to dock.
    commands
        .spawn((
            Mesh3d(meshes.add(coriolis_mesh())),
            MeshMaterial3d(materials.add(StandardMaterial {
                base_color: Color::srgb(0.62, 0.64, 0.7),
                emissive: LinearRgba::rgb(0.06, 0.12, 0.18),
                perceptual_roughness: 0.75,
                ..default()
            })),
            Transform::from_translation(STATION_POS).with_scale(Vec3::splat(STATION_SCALE)),
            StationSpin(0.3),
        ))
        .with_children(|station| {
            // Docking slot: a dark recessed rectangle on the +Z face (unit-space,
            // scaled with the parent). Emissive rim so it reads as the entrance.
            station.spawn((
                Mesh3d(meshes.add(Cuboid::new(0.5, 0.16, 0.08))),
                MeshMaterial3d(materials.add(StandardMaterial {
                    base_color: Color::srgb(0.02, 0.02, 0.03),
                    emissive: LinearRgba::rgb(0.3, 0.6, 0.9),
                    ..default()
                })),
                Transform::from_xyz(0.0, 0.0, 1.0),
            ));
        });

    // Full-screen flash for jumps (hidden until in transit).
    commands.spawn((
        Node { position_type: PositionType::Absolute, width: Val::Percent(100.0), height: Val::Percent(100.0), ..default() },
        BackgroundColor(Color::srgba(0.8, 0.9, 1.0, 0.55)),
        Visibility::Hidden,
        TransitVeil,
    ));

    // Starfield backdrop.
    let star_mesh = meshes.add(Sphere::new(1.4));
    let star_mat = materials.add(StandardMaterial {
        base_color: Color::WHITE,
        emissive: LinearRgba::rgb(1.5, 1.5, 1.7),
        unlit: true,
        ..default()
    });
    // Placed well beyond the corridor: at 5000 km the parallax over a 300 km
    // crossing is under 6%, which reads as a fixed backdrop.
    for (i, p) in starfield(650).into_iter().enumerate() {
        // Vary each star's size a little (deterministic per index) so the field
        // reads as depth rather than uniform dots.
        let scale = (0.5 + hash01(i as u32 ^ 0x1234_5678) * 1.3) * 8_100.0;
        commands.spawn((
            Mesh3d(star_mesh.clone()),
            MeshMaterial3d(star_mat.clone()),
            Transform::from_translation(p * 5_000_000.0).with_scale(Vec3::splat(scale)),
        ));
    }

    // Space dust: near specks that stream past the camera, so speed reads as
    // motion. The starfield above is too far away to show any.
    let dust_mesh = meshes.add(Sphere::new(1.0));
    let dust_mat = materials.add(StandardMaterial {
        base_color: Color::srgb(0.55, 0.55, 0.6),
        emissive: LinearRgba::rgb(0.35, 0.35, 0.4),
        unlit: true,
        ..default()
    });
    for (i, p) in starfield(DUST_COUNT).into_iter().enumerate() {
        let r = hash01(i as u32 ^ 0x0d05_7d05) * DUST_HALF_EXTENT;
        commands.spawn((
            Dust,
            Mesh3d(dust_mesh.clone()),
            MeshMaterial3d(dust_mat.clone()),
            Transform::from_translation(p * r).with_scale(Vec3::splat(DUST_RADIUS)),
        ));
    }

    // Agent ships render from the data-driven visuals (mesh + tint per ship type).
    commands.insert_resource(ship_visuals);

    // Laser shots. One glowing material per player weapon (pulse=cyan,
    // cannon=amber, scatter=green, beam=pale blue).
    let mut bolt_mat = |r: f32, g: f32, b: f32| {
        materials.add(StandardMaterial {
            base_color: Color::srgb(r.min(1.0), g.min(1.0), b.min(1.0)),
            emissive: LinearRgba::rgb(r, g, b),
            unlit: true,
            ..default()
        })
    };
    commands.insert_resource(LaserAssets {
        mesh: meshes.add(Cuboid::new(1.0, 1.0, 1.0)),
        player: [
            bolt_mat(0.5, 4.0, 4.0),
            bolt_mat(5.0, 2.2, 0.5),
            bolt_mat(0.8, 4.5, 1.2),
            bolt_mat(1.5, 5.0, 6.0),
        ],
        enemy: bolt_mat(4.0, 0.8, 0.3),
        ally: bolt_mat(0.3, 3.2, 3.6),
    });

    // Missile assets: a small elongated body, bright per faction.
    commands.insert_resource(MissileAssets {
        mesh: meshes.add(Capsule3d::new(5.0, 28.0)),
        player: bolt_mat(3.0, 3.0, 1.0),
        enemy: bolt_mat(3.5, 0.9, 0.6),
    });


    // Cargo canisters: a small tumbling crate with a faint glow.
    commands.insert_resource(CargoAssets {
        mesh: meshes.add(Cuboid::new(31.0, 31.0, 43.0)),
        material: materials.add(StandardMaterial {
            base_color: Color::srgb(0.65, 0.5, 0.3),
            emissive: LinearRgba::rgb(0.3, 0.2, 0.05),
            perceptual_roughness: 0.8,
            ..default()
        }),
    });

    // Explosion visuals: a growing central flash plus a burst of fragments.
    commands.insert_resource(ExplosionAssets {
        flash_mesh: meshes.add(Sphere::new(1.0)),
        flash_mat: materials.add(StandardMaterial {
            base_color: Color::srgb(1.0, 0.85, 0.5),
            emissive: LinearRgba::rgb(8.0, 4.5, 1.5),
            unlit: true,
            ..default()
        }),
        frag_mesh: meshes.add(Sphere::new(9.0)),
        frag_mat: materials.add(StandardMaterial {
            base_color: Color::srgb(1.0, 0.6, 0.25),
            emissive: LinearRgba::rgb(5.0, 1.8, 0.5),
            unlit: true,
            ..default()
        }),
    });

    // A reticle on the locked target, hidden until there is a lock (see
    // `targeting`). Lasers hit instantly, so there is no lead pip.
    commands.spawn((
        TargetReticle,
        Mesh3d(meshes.add(Torus { minor_radius: 4.0, major_radius: 75.0 })),
        MeshMaterial3d(materials.add(StandardMaterial {
            base_color: Color::srgb(1.0, 0.4, 0.4),
            emissive: LinearRgba::rgb(4.5, 0.8, 0.8),
            unlit: true,
            ..default()
        })),
        Transform::default(),
        Visibility::Hidden,
    ));

    // Contact scanner: a round panel bottom-left with a centre dot (you) and a
    // pool of blips that `update_radar` repositions and recolours each frame.
    let radar_d = RADAR_RADIUS_PX * 2.0;
    commands
        .spawn((
            RadarRoot,
            Node {
                position_type: PositionType::Absolute,
                bottom: Val::Px(16.0),
                left: Val::Px(16.0),
                width: Val::Px(radar_d),
                height: Val::Px(radar_d),
                border: UiRect::all(Val::Px(1.5)),
                ..default()
            },
            BorderColor(Color::srgba(0.4, 0.9, 1.0, 0.5)),
            BorderRadius::MAX,
            BackgroundColor(Color::srgba(0.02, 0.06, 0.12, 0.35)),
        ))
        .with_children(|root| {
            root.spawn((
                Node {
                    position_type: PositionType::Absolute,
                    left: Val::Px(RADAR_RADIUS_PX - 2.0),
                    top: Val::Px(RADAR_RADIUS_PX - 2.0),
                    width: Val::Px(4.0),
                    height: Val::Px(4.0),
                    ..default()
                },
                BackgroundColor(Color::srgb(0.7, 0.9, 1.0)),
                BorderRadius::MAX,
            ));
            for _ in 0..RADAR_BLIPS {
                root.spawn((
                    RadarBlip,
                    Node {
                        position_type: PositionType::Absolute,
                        width: Val::Px(RADAR_BLIP_PX),
                        height: Val::Px(RADAR_BLIP_PX),
                        ..default()
                    },
                    BackgroundColor(Color::srgb(1.0, 0.3, 0.3)),
                    BorderRadius::MAX,
                    Visibility::Hidden,
                ));
            }
        });

    commands.spawn((
        Text::new(""),
        TextFont { font_size: 15.0, ..default() },
        TextColor(Color::srgb(0.75, 0.9, 1.0)),
        Node { position_type: PositionType::Absolute, top: Val::Px(14.0), left: Val::Px(16.0), ..default() },
        Hud,
    ));

    // --- Ship instrument gauges (bottom-right cluster, Oolite-style) ---
    let gauges = commands
        .spawn((
            Node {
                position_type: PositionType::Absolute,
                bottom: Val::Px(16.0),
                right: Val::Px(16.0),
                width: Val::Px(190.0),
                flex_direction: FlexDirection::Column,
                row_gap: Val::Px(4.0),
                padding: UiRect::all(Val::Px(8.0)),
                ..default()
            },
            BackgroundColor(Color::srgba(0.02, 0.06, 0.12, 0.35)),
            BorderRadius::all(Val::Px(4.0)),
        ))
        .id();
    spawn_bar(&mut commands, gauges, "SPD", Color::srgb(0.5, 0.9, 0.6), SpeedFill);
    spawn_bar(&mut commands, gauges, "THR", Color::srgb(0.4, 0.8, 1.0), ThrottleFill);
    spawn_bar(&mut commands, gauges, "HULL", Color::srgb(1.0, 0.7, 0.3), HullFill);
    spawn_bar(&mut commands, gauges, "SHLD", Color::srgb(0.4, 0.7, 1.0), ShieldFill);
    spawn_bar(&mut commands, gauges, "FUEL", Color::srgb(0.9, 0.75, 0.35), FuelFill);
    spawn_bar(&mut commands, gauges, "TEMP", Color::srgb(0.5, 0.85, 1.0), TempFill);
    spawn_bar(&mut commands, gauges, "ENRG", Color::srgb(0.55, 1.0, 0.6), EnergyFill);
    spawn_indicator(&mut commands, gauges, "ROLL", RollKnob);
    spawn_indicator(&mut commands, gauges, "PTCH", PitchKnob);

    // --- Compass disc (bottom-centre): a blip pointing to the station ---
    let compass = commands
        .spawn((
            Node {
                position_type: PositionType::Absolute,
                bottom: Val::Px(16.0),
                left: Val::Percent(50.0),
                width: Val::Px(64.0),
                height: Val::Px(64.0),
                margin: UiRect { left: Val::Px(-32.0), ..default() },
                border: UiRect::all(Val::Px(1.5)),
                ..default()
            },
            BorderColor(Color::srgba(0.4, 0.9, 1.0, 0.5)),
            BorderRadius::MAX,
            BackgroundColor(Color::srgba(0.02, 0.06, 0.12, 0.3)),
        ))
        .id();
    // Centre dot (you).
    commands.spawn((
        Node {
            position_type: PositionType::Absolute,
            left: Val::Px(29.0),
            top: Val::Px(29.0),
            width: Val::Px(3.0),
            height: Val::Px(3.0),
            ..default()
        },
        BackgroundColor(Color::srgb(0.6, 0.8, 1.0)),
        BorderRadius::MAX,
        ChildOf(compass),
    ));
    // Station blip (repositioned each frame by `update_indicators`).
    commands.spawn((
        CompassDot,
        Node {
            position_type: PositionType::Absolute,
            left: Val::Px(27.0),
            top: Val::Px(3.0),
            width: Val::Px(6.0),
            height: Val::Px(6.0),
            ..default()
        },
        BackgroundColor(Color::srgb(0.4, 1.0, 0.6)),
        BorderRadius::MAX,
        ChildOf(compass),
    ));

    // --- Locked-target panel (top-right, shown only when a target is locked) ---
    let tpanel = commands
        .spawn((
            TargetPanel,
            Node {
                position_type: PositionType::Absolute,
                top: Val::Px(16.0),
                right: Val::Px(16.0),
                width: Val::Px(210.0),
                flex_direction: FlexDirection::Column,
                row_gap: Val::Px(4.0),
                padding: UiRect::all(Val::Px(8.0)),
                ..default()
            },
            BackgroundColor(Color::srgba(0.12, 0.03, 0.03, 0.4)),
            BorderRadius::all(Val::Px(4.0)),
            Visibility::Hidden,
        ))
        .id();
    commands.spawn((
        TargetText,
        Text::new(""),
        TextFont { font_size: 12.0, ..default() },
        TextColor(Color::srgb(1.0, 0.8, 0.8)),
        ChildOf(tpanel),
    ));
    spawn_bar(&mut commands, tpanel, "HULL", Color::srgb(1.0, 0.5, 0.4), TargetHullFill);
    spawn_bar(&mut commands, tpanel, "SHLD", Color::srgb(0.5, 0.7, 1.0), TargetShieldFill);

    // --- Fixed gunsight at screen centre (aim reference for fixed weapons) ---
    commands.spawn((
        Node {
            position_type: PositionType::Absolute,
            left: Val::Percent(50.0),
            top: Val::Percent(50.0),
            width: Val::Px(10.0),
            height: Val::Px(10.0),
            margin: UiRect { left: Val::Px(-5.0), top: Val::Px(-5.0), ..default() },
            border: UiRect::all(Val::Px(1.5)),
            ..default()
        },
        BorderColor(Color::srgba(0.6, 0.9, 1.0, 0.7)),
        BorderRadius::MAX,
    ));
}

/// Advance the simulation one tick per fixed step (applying any queued commands).
fn advance_sim(mut sim: ResMut<Sim>) {
    sim.0.world_mut().tick();
}

/// Toggle docking with the station: `Space` docks when in range (and stops the
/// ship), or undocks when docked.
#[allow(clippy::too_many_arguments)]
fn dock_input(
    keys: Res<ButtonInput<KeyCode>>,
    mut commands: Commands,
    mut cockpit: ResMut<Cockpit>,
    mut request: ResMut<SaveRequest>,
    mut approach: ResMut<Approach>,
    outfit: Res<Outfit>,
    sfx: Res<Sfx>,
    mut energy: ResMut<Energy>,
    station: Query<&Transform, With<StationSpin>>,
    mut ship: Query<&mut Flight, With<PlayerShip>>,
) {
    let Ok(mut f) = ship.single_mut() else { return };
    let Ok(station_tf) = station.single() else { return };
    let slot = station_slot(station_tf);

    // Judge the approach every frame, docked or not, so the HUD can coach a pilot
    // in rather than only telling them afterwards that it did not work.
    let verdict = if cockpit.docked {
        None
    } else {
        Some(docking::evaluate(
            f.0.position,
            f.0.forward(),
            f.0.up(),
            f.0.speed(),
            &slot,
        ))
    };
    approach.verdict = verdict;

    if !keys.just_pressed(KeyCode::Space) {
        return;
    }
    if cockpit.docked {
        cockpit.docked = false;
        return;
    }

    // A docking computer flies it for you from a generous distance. That is the
    // entire value of the item, and the reason the skill test above had to exist
    // before it was worth 3,000cr (REVIEW.md 3.4).
    let auto = outfit.docking_computer && f.0.position.distance(slot.position) < AUTODOCK_RANGE;
    if auto || verdict == Some(docking::Verdict::Cleared) {
        play(&mut commands, &sfx.dock);
        // The station services the ship: a full bank, and the laser cooled.
        energy.0.level = energy.0.capacity;
        cockpit.docked = true;
        cockpit.screen = Screen::Market;
        f.0.halt();
        // Docking no longer refuels and rearms for free: fuel and ordnance are
        // bought in the outfitter, which is what makes a long jump a decision
        // (REVIEW.md 3.2). A scenario with no `station` prices still gives them
        // away, so nothing that predates the outfitter changes.
        //
        // Elite's save point. Docking is the one moment the pilot's state is
        // unambiguous, so it is where the career is written to disk.
        request.0 = true;
    }
}

/// Flying into the station hurts.
///
/// A dock you can fail is only a skill test if failing costs something; without
/// this the worst outcome of a botched approach is having to go round again, which
/// is not a stake. Damage scales with the speed of the impact and is rate-limited
/// so grinding along the hull is a series of thumps, not sixty a second.
fn station_collision(
    time: Res<Time>,
    mut approach: ResMut<Approach>,
    cockpit: Res<Cockpit>,
    station: Query<&Transform, With<StationSpin>>,
    mut ship: Query<(&Flight, &mut Combat), With<PlayerShip>>,
) {
    approach.hit_cooldown = (approach.hit_cooldown - time.delta_secs()).max(0.0);
    if cockpit.docked || approach.hit_cooldown > 0.0 {
        return;
    }
    let (Ok((f, mut health)), Ok(station_tf)) = (ship.single_mut(), station.single()) else {
        return;
    };
    let verdict = approach.verdict.unwrap_or(docking::Verdict::Away);
    if let Some(damage) =
        docking::collision(f.0.position, f.0.speed(), station_tf.translation, verdict)
    {
        health.0.take_damage(damage);
        approach.hit_cooldown = COLLISION_INTERVAL;
    }
}

/// While docked, browse the local market and buy/sell through the command
/// pipeline: Up/Down select a commodity, `[`/`]` adjust quantity, `B`/`S` trade.
fn trade_input(
    keys: Res<ButtonInput<KeyCode>>,
    mut cockpit: ResMut<Cockpit>,
    mut sim: ResMut<Sim>,
    player: Res<PlayerState>,
) {
    if !cockpit.docked {
        return;
    }
    // `O` swaps between the market and the outfitter.
    if keys.just_pressed(KeyCode::KeyO) {
        cockpit.screen = match cockpit.screen {
            Screen::Market => Screen::Outfitter,
            Screen::Outfitter => Screen::Market,
        };
    }
    if cockpit.screen != Screen::Market {
        return;
    }
    let Some(sys) = player.system else {
        return;
    };
    let goods_len = sim.0.world().markets()[sys.index()].goods.len();
    if goods_len == 0 {
        return;
    }
    if keys.just_pressed(KeyCode::ArrowUp) {
        cockpit.cursor = cockpit.cursor.saturating_sub(1);
    }
    if keys.just_pressed(KeyCode::ArrowDown) {
        cockpit.cursor = (cockpit.cursor + 1).min(goods_len - 1);
    }
    if keys.just_pressed(KeyCode::BracketLeft) {
        cockpit.qty = cockpit.qty.saturating_sub(1).max(1);
    }
    if keys.just_pressed(KeyCode::BracketRight) {
        cockpit.qty = (cockpit.qty + 1).min(50);
    }

    let commodity = sim.0.world().markets()[sys.index()]
        .goods
        .keys()
        .nth(cockpit.cursor)
        .copied();
    let Some(commodity) = commodity else {
        return;
    };
    if keys.just_pressed(KeyCode::KeyB) {
        sim.0.queue_command(Command::Buy { player: PLAYER, trader: player.trader, commodity, qty: cockpit.qty });
    }
    if keys.just_pressed(KeyCode::KeyS) {
        sim.0.queue_command(Command::Sell { player: PLAYER, trader: player.trader, commodity, qty: cockpit.qty });
    }
}

/// The station outfitter: the equipment ladder, plus fuel and ordnance.
///
/// Elite's compulsion loop was a known price list you saved toward, and each
/// purchase visibly widened where you could survive (REVIEW.md 3.2). Everything
/// here goes through the command pipeline, so the sim validates the tech gate and
/// the money; the cockpit only asks.
///
/// Up/Down select · `B` buy · `V` sell back · `F` fill the tank · `R` rearm.
#[allow(clippy::too_many_arguments)]
fn outfitter_input(
    keys: Res<ButtonInput<KeyCode>>,
    mut cockpit: ResMut<Cockpit>,
    mut sim: ResMut<Sim>,
    player: Res<PlayerState>,
    outfit: Res<Outfit>,
    mut fuel: ResMut<Fuel>,
    mut missiles: ResMut<PlayerMissile>,
) {
    if !cockpit.docked || cockpit.screen != Screen::Outfitter {
        return;
    }
    let Some(sys) = player.system else { return };

    // What this station stocks: the tech gate is applied here so the list the
    // pilot sees is the list the sim will accept.
    let stock: Vec<EquipmentId> = {
        let reg = sim.0.world().registry();
        reg.equipment_for_tech(reg.system(sys).tech_level).map(|(id, _)| id).collect()
    };
    if stock.is_empty() {
        return;
    }
    if keys.just_pressed(KeyCode::ArrowUp) {
        cockpit.outfit_cursor = cockpit.outfit_cursor.saturating_sub(1);
    }
    if keys.just_pressed(KeyCode::ArrowDown) {
        cockpit.outfit_cursor = (cockpit.outfit_cursor + 1).min(stock.len() - 1);
    }
    let selected = stock[cockpit.outfit_cursor.min(stock.len() - 1)];

    if keys.just_pressed(KeyCode::KeyB) {
        sim.0.queue_command(Command::BuyEquipment {
            player: PLAYER,
            trader: player.trader,
            equipment: selected,
        });
    }
    if keys.just_pressed(KeyCode::KeyV) {
        sim.0.queue_command(Command::SellEquipment {
            player: PLAYER,
            trader: player.trader,
            equipment: selected,
        });
    }

    // Fuel: buy the tank up to full, in tenths of a light-year. The cockpit owns
    // the tank, so it adds the fuel; the sim takes the money. If the station is
    // free (no `station` prices in the scenario) the command is refused and the
    // tank is simply filled, preserving the pre-outfitter behaviour.
    if keys.just_pressed(KeyCode::KeyF) {
        let missing = ((MAX_FUEL - fuel.0) * 10.0).round().max(0.0) as u32;
        if missing > 0 {
            match station_prices(&sim) {
                Some(_) => {
                    let afford = affordable_fuel(&sim, player.trader, missing);
                    if afford > 0 {
                        sim.0.queue_command(Command::BuyFuel {
                            player: PLAYER,
                            trader: player.trader,
                            tenths: afford,
                        });
                        fuel.0 = (fuel.0 + afford as f32 / 10.0).min(MAX_FUEL);
                    }
                }
                None => fuel.0 = MAX_FUEL,
            }
        }
    }

    // Ordnance: fill the rack, if one is fitted.
    if keys.just_pressed(KeyCode::KeyR) && outfit.missile_capacity > missiles.ammo {
        let want = outfit.missile_capacity - missiles.ammo;
        match station_prices(&sim) {
            Some((_, missile_price)) => {
                let can = affordable_count(&sim, player.trader, missile_price, want);
                if can > 0 {
                    sim.0.queue_command(Command::BuyMissiles {
                        player: PLAYER,
                        trader: player.trader,
                        count: can,
                    });
                    missiles.ammo += can;
                }
            }
            None => missiles.ammo = outfit.missile_capacity,
        }
    }
}

/// The station's prices for this run, or `None` when the scenario leaves fuel and
/// ordnance free.
fn station_prices(sim: &Sim) -> Option<(i64, i64)> {
    sim.0.world().station_prices().map(|s| (s.fuel_price, s.missile_price))
}

/// How many tenths of fuel the player can actually pay for, capped at `want`.
fn affordable_fuel(sim: &Sim, trader: drift_economy::TraderId, want: u32) -> u32 {
    let Some((price, _)) = station_prices(sim) else { return want };
    affordable_count(sim, trader, price, want)
}

/// How many units at `price` the player can pay for, capped at `want`.
fn affordable_count(sim: &Sim, trader: drift_economy::TraderId, price: i64, want: u32) -> u32 {
    if price <= 0 {
        return want;
    }
    let capital = sim
        .0
        .world()
        .traders()
        .iter()
        .find(|t| t.id == trader)
        .map_or(0, |t| t.capital);
    want.min((capital / price).max(0) as u32)
}

/// Number keys 1-9 jump to the Nth connected system, through the command pipeline.
/// Disabled while docked (undock to fly and jump).
fn jump_input(
    keys: Res<ButtonInput<KeyCode>>,
    mut sim: ResMut<Sim>,
    player: Res<PlayerState>,
    cockpit: Res<Cockpit>,
    fuel: Res<Fuel>,
    mut pending: ResMut<PendingJump>,
    mut notice: ResMut<Notice>,
) {
    const DIGITS: [KeyCode; 9] = [
        KeyCode::Digit1, KeyCode::Digit2, KeyCode::Digit3, KeyCode::Digit4, KeyCode::Digit5,
        KeyCode::Digit6, KeyCode::Digit7, KeyCode::Digit8, KeyCode::Digit9,
    ];
    if !keys.any_just_pressed(DIGITS) || pending.0.is_some() {
        return; // one jump in flight at a time
    }
    if cockpit.docked {
        notice.set("JUMP: undock first");
        return;
    }
    let Some(sys) = player.system else {
        return; // cannot jump mid-transit
    };
    let reg = sim.0.world().registry();
    let here = reg.system(sys).position;
    let connections: Vec<(SystemId, f32, String)> = reg
        .system(sys)
        .connections
        .iter()
        .map(|&dest| {
            let d = reg.system(dest);
            (dest, nav::jump_distance(here, d.position), d.name.clone())
        })
        .collect();
    for (i, (dest, dist, name)) in connections.into_iter().enumerate().take(9) {
        if keys.just_pressed(DIGITS[i]) {
            // Hyperspace costs fuel by distance; refuse a jump the tank can't make.
            // The tank is *not* debited here — `sync_system` charges it only once
            // the sim confirms the trader actually left.
            if !nav::can_jump(fuel.0, dist) {
                notice.set(format!(
                    "JUMP REFUSED: {} needs {:.1} fuel, tank has {:.1}. Refuel at the outfitter [O].",
                    name,
                    nav::jump_fuel_cost(dist),
                    fuel.0
                ));
            } else {
                sim.0.queue_command(Command::Jump { player: PLAYER, trader: player.trader, dest });
                pending.0 = Some(QueuedJump {
                    from: sys,
                    cost: nav::jump_fuel_cost(dist),
                    queued_at: sim.0.world().tick_count().get(),
                });
            }
        }
    }
}

/// Read the player trader's location from the sim into [`PlayerState`]; on arrival
/// at a new system, reset the ship to the origin so it "warps in".
#[allow(clippy::too_many_arguments)]
fn sync_system(
    sim: Res<Sim>,
    mut commands: Commands,
    sfx: Res<Sfx>,
    mut player: ResMut<PlayerState>,
    mut pending: ResMut<PendingJump>,
    mut fuel: ResMut<Fuel>,
    mut notice: ResMut<Notice>,
    mut ship: Query<&mut Flight, With<PlayerShip>>,
) {
    let current = sim
        .0
        .world()
        .traders()
        .iter()
        .find(|t| t.id == player.trader)
        .and_then(|t| match t.location {
            TraderLocation::Docked(s) => Some(s),
            _ => None,
        });
    player.system = current;

    // Settle a queued jump against what the sim actually did. Leaving the origin
    // (in transit, or already arrived) means the command was accepted, so the tank
    // is charged now; still being docked at the origin a tick later means it was
    // refused, and the pilot keeps their fuel.
    if let Some(q) = &pending.0 {
        if current != Some(q.from) {
            fuel.0 = (fuel.0 - q.cost).max(0.0);
            pending.0 = None;
        } else if sim.0.world().tick_count().get() > q.queued_at {
            pending.0 = None;
            notice.set("JUMP REFUSED by the hyperspace network");
        }
    }

    if current.is_some() && current != player.rendered {
        // Arriving somewhere new.
        if player.rendered.is_some() {
            play(&mut commands, &sfx.jump);
        }
        player.rendered = current;
        if let Ok(mut f) = ship.single_mut() {
            f.0 = Ship::default();
        }
    }
}

/// The generated sound bank, built once at startup (see [`sound`]).
#[derive(Resource)]
struct Sfx {
    laser: Handle<AudioSource>,
    cannon: Handle<AudioSource>,
    hit: Handle<AudioSource>,
    explosion: Handle<AudioSource>,
    dock: Handle<AudioSource>,
    promote: Handle<AudioSource>,
    jump: Handle<AudioSource>,
}

/// Build the sound bank from synthesized WAVs. No asset files: every clip is
/// generated here, deterministically, so the repository stays text (see the
/// [`sound`] module docs).
fn build_sfx(audio: &mut Assets<AudioSource>) -> Sfx {
    let mut add = |bytes: Vec<u8>| audio.add(AudioSource { bytes: bytes.into() });
    Sfx {
        // A pulse is bright and short; the cannon is lower and heavier, so the
        // pilot can hear which weapon is selected without reading the HUD.
        laser: add(sound::laser(920.0, 260.0, 0.13)),
        cannon: add(sound::laser(420.0, 90.0, 0.26)),
        hit: add(sound::hit(0.22)),
        explosion: add(sound::explosion(0.7)),
        dock: add(sound::chime(392.0, 587.0, 0.5)),
        promote: add(sound::chime(523.0, 784.0, 0.7)),
        jump: add(sound::jump(1.1)),
    }
}

/// Play a one-shot clip that despawns itself when it finishes.
fn play(commands: &mut Commands, clip: &Handle<AudioSource>) {
    commands.spawn((
        AudioPlayer(clip.clone()),
        PlaybackSettings::DESPAWN,
    ));
}

/// Police scans — the other half of contraband./// Police scans — the other half of contraband.
///
/// Drift had the law (legal status, a navy that hunts a fugitive) but nothing
/// illegal to carry, so every cargo decision was pure margin and nothing in the
/// hold was itself a risk (REVIEW.md 3.5). A navy ship that flies alongside you
/// for [`SCAN_TIME`] in a policed system runs your hold: contraband is seized
/// through the command pipeline and the bounty goes on your head.
///
/// The flight layer decides the scan for the same reason it decides a fight — it
/// is the thing that knows where the ships actually are — and the sim, which owns
/// the cargo, performs the seizure.
///
/// Anarchies do not scan ([`SCAN_MIN_GOVERNMENT`]), which is precisely why the
/// contraband is traded there.
#[allow(clippy::too_many_arguments)]
fn police_scan(
    time: Res<Time>,
    mut sim: ResMut<Sim>,
    pstate: Res<PlayerState>,
    cockpit: Res<Cockpit>,
    mut scan: ResMut<Scan>,
    mut rap: ResMut<Rap>,
    player: Query<&Transform, With<PlayerShip>>,
    navy: Query<&Transform, (With<Ally>, Without<PlayerShip>)>,
) {
    let dt = time.delta_secs();
    scan.message = (scan.message - dt).max(0.0);
    let Some(sys) = pstate.system else {
        scan.progress = 0.0;
        return;
    };
    if cockpit.docked {
        scan.progress = 0.0;
        return;
    }
    let government = sim.0.world().registry().system(sys).government;
    if government <= SCAN_MIN_GOVERNMENT {
        scan.progress = 0.0;
        return;
    }
    let Ok(ptf) = player.single() else { return };
    let alongside = navy
        .iter()
        .any(|tf| tf.translation.distance(ptf.translation) < SCAN_RANGE);
    if !alongside {
        // Break contact and the scan lapses — outrunning the police is a real out.
        scan.progress = (scan.progress - dt).max(0.0);
        return;
    }
    // A stricter government scans faster.
    scan.progress += dt * (government as f32 / 7.0 + 0.4);
    if scan.progress < SCAN_TIME {
        return;
    }
    scan.progress = 0.0;

    let carrying = {
        let world = sim.0.world();
        let reg = world.registry();
        world
            .traders()
            .iter()
            .find(|t| t.id == pstate.trader)
            .is_some_and(|t| t.cargo.iter().any(|(c, q)| *q > 0 && reg.commodity(*c).illegal))
    };
    scan.message = 5.0;
    scan.found = carrying;
    if carrying {
        sim.0.queue_command(Command::Confiscate { player: PLAYER, trader: pstate.trader });
        rap.bounty += SMUGGLING_BOUNTY;
    }
}

/// Mirror the equipment fitted to the player's trader/// Mirror the equipment fitted to the player's trader into the cockpit's
/// capability flags.
///
/// The simulation is authoritative — it took the money — so this is a pure read,
/// run every frame. Cheap: a handful of items on one trader.
fn sync_outfit(sim: Res<Sim>, player: Res<PlayerState>, mut outfit: ResMut<Outfit>) {
    let mut fresh = Outfit::default();
    // The pulse laser is part of the hull, not a purchase.
    fresh.weapons[0] = true;
    let world = sim.0.world();
    if let Some(t) = world.traders().iter().find(|t| t.id == player.trader) {
        let reg = world.registry();
        for item in &t.equipment {
            match reg.equipment(*item).kind {
                EquipmentKind::Weapon { mount } => {
                    if let Some(slot) = fresh.weapons.get_mut(mount as usize) {
                        *slot = true;
                    }
                }
                EquipmentKind::MissileRack { capacity } => {
                    fresh.missile_capacity += capacity;
                }
                EquipmentKind::Ecm => fresh.ecm = true,
                EquipmentKind::CargoScoop => fresh.cargo_scoop = true,
                EquipmentKind::Injectors => fresh.injectors = true,
                EquipmentKind::DockingComputer => fresh.docking_computer = true,
                // The hold is the sim's business; `World::hold_capacity` accounts
                // for it and the HUD reads that.
                EquipmentKind::CargoBay { .. } => {}
            }
        }
    }
    *outfit = fresh;
}

/// (Re)spawn the current system's sim traders as flown civilian traffic on each
/// arrival, mirroring [`manage_hostiles`]. A trader that docks or is destroyed
/// stays gone until the player leaves and returns; neither reaches the sim.
fn manage_traders(
    mut commands: Commands,
    sim: Res<Sim>,
    player: Res<PlayerState>,
    mut arena: ResMut<Arena>,
    ships: Res<ShipVisuals>,
    traders: Query<Entity, With<Civilian>>,
) {
    if arena.traders_last == player.system && player.system.is_some() {
        return;
    }
    arena.traders_last = player.system;
    for e in &traders {
        commands.entity(e).despawn();
    }
    let Some(sys) = player.system else { return };
    let world = sim.0.world();
    for t in world.traders() {
        if t.id != player.trader && t.location == TraderLocation::Docked(sys) {
            let (health, handling) = ship_stats(world.registry(), t.ship);
            let nerve = ai::flee_threshold(world.registry().ship(t.ship).hull);
            // Offset from the patrol ids `corridor_pos` also lays out, so a trader
            // does not start on top of a pirate with the same number.
            let at = corridor_pos(t.id.0.wrapping_mul(31).wrapping_add(11));
            let e = commands
                .spawn((
                    Civilian(t.id),
                    Brain::default(),
                    Flight(Ship { position: at, handling, ..default() }),
                    Combat(health),
                    Nerve(nerve),
                    Transform::from_translation(at),
                    Visibility::default(),
                ))
                .id();
            ships.attach(&mut commands, e, t.ship);
        }
    }
}

/// A deterministic visual identity for a system: `(star colour, star scale,
/// planet colour, planet position)`, derived from the system id so each place
/// looks distinct but is identical every run.
fn system_flavour(sys: SystemId) -> (Color, f32, Color, Vec3) {
    let h = sys.0.wrapping_mul(2_654_435_761);
    let hue = (h % 360) as f32;
    let star = Color::hsl(hue, 0.75, 0.62);
    let star_scale = 0.8 + (h / 360 % 5) as f32 * 0.16;
    let planet = Color::hsl((hue + 150.0) % 360.0, 0.5, 0.5);
    let side = if h.is_multiple_of(2) { 1.0 } else { -1.0 };
    let planet_pos = PLANET_POS
        + Vec3::new(
            side * 700.0,
            (h / 7 % 4) as f32 * 260.0,
            -((h / 11 % 3) as f32) * 900.0,
        );
    (star, star_scale, planet, planet_pos)
}

/// Re-colour and reposition the star and planet when the player arrives in a new
/// system, so each system reads as its own place.
fn apply_flavour(
    player: Res<PlayerState>,
    mut scenery: ResMut<Scenery>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    mut bodies: Query<(&mut Transform, &MeshMaterial3d<StandardMaterial>)>,
) {
    let Some(sys) = player.system else {
        return;
    };
    if scenery.last == Some(sys) {
        return;
    }
    scenery.last = Some(sys);
    let (star_col, star_scale, planet_col, planet_pos) = system_flavour(sys);

    if let Ok((mut tf, mat)) = bodies.get_mut(scenery.star) {
        tf.scale = Vec3::splat(star_scale);
        if let Some(m) = materials.get_mut(&mat.0) {
            let l = star_col.to_linear();
            m.base_color = star_col;
            m.emissive = LinearRgba::rgb(l.red * 3.0, l.green * 3.0, l.blue * 3.0);
        }
    }
    if let Ok((mut tf, mat)) = bodies.get_mut(scenery.planet) {
        tf.translation = planet_pos;
        if let Some(m) = materials.get_mut(&mat.0) {
            m.base_color = planet_col;
        }
    }
}

/// Slowly rotate bodies tagged [`Spin`] for a sense of life.
fn spin(time: Res<Time>, mut q: Query<(&mut Transform, &Spin)>) {
    let dt = time.delta_secs();
    for (mut tf, s) in &mut q {
        tf.rotate_y(s.0 * dt);
    }
}

/// Roll a Coriolis station about its docking axis (local `+Z`), so its slot
/// sweeps round as it faces you — the signature Oolite station motion.
fn spin_station(time: Res<Time>, mut q: Query<(&mut Transform, &StationSpin)>) {
    let dt = time.delta_secs();
    for (mut tf, s) in &mut q {
        tf.rotate_local_z(s.0 * dt);
    }
}

/// Show the full-screen flash while the trader is jumping between systems.
fn transit_veil(player: Res<PlayerState>, mut veil: Query<&mut Visibility, With<TransitVeil>>) {
    if let Ok(mut v) = veil.single_mut() {
        *v = if player.system.is_none() { Visibility::Visible } else { Visibility::Hidden };
    }
}

/// A hull's flight-layer combat stats, read from the content that already
/// describes it.
///
/// `ShipDef` carries `hull`, `max_speed` and a full `CombatStats` block, all
/// loaded and validated, and until now the flight layer ignored every number of
/// it: each pirate was the same hardcoded `Health::new(40.0, 20.0, 1.0)` and
/// everything that flew shared one `MAX_SPEED`. Ships were data-driven in
/// appearance only — a Sidewinder and an Anaconda looked different and fought
/// identically (REVIEW.md 3.11).
///
/// The scaling that keeps the reference hull exactly as it was tuned lives in
/// [`Health::from_stats`] and [`Handling::from_stats`].
fn ship_stats(registry: &drift_mods::Registry, ship: ShipId) -> (Health, Handling) {
    let def = registry.ship(ship);
    let combat = def.combat;
    (
        Health::from_stats(def.hull, combat.map(|c| (c.shield, c.shield_regen))),
        Handling::from_def(def.max_speed, def.flight),
    )
}

/// Fresh health for the player's own ship, from the hull they fly.
fn player_health(registry: &drift_mods::Registry, ship: ShipId) -> Health {
    ship_stats(registry, ship).0
}

/// Fire a laser shot; `laser_hits` resolves and draws it.
fn spawn_laser(commands: &mut Commands, assets: &LaserAssets, material: &Handle<StandardMaterial>, laser: Laser) {
    commands.spawn((
        Mesh3d(assets.mesh.clone()),
        MeshMaterial3d(material.clone()),
        Transform::default(),
        Visibility::Hidden,
        laser,
    ));
}

/// (Re)spawn the current system's pirates as live hostiles on each jump; destroyed
/// hostiles stay dead until you leave and return.
#[allow(clippy::too_many_arguments)]
fn manage_hostiles(
    mut commands: Commands,
    sim: Res<Sim>,
    player: Res<PlayerState>,
    mut arena: ResMut<Arena>,
    ships: Res<ShipVisuals>,
    hostiles: Query<Entity, With<Hostile>>,
    mut tribute: ResMut<Tribute>,
    practice: Res<PracticePirates>,
) {
    let Some(sys) = player.system else {
        // In transit or destroyed: clear the local battle; it rebuilds on arrival.
        for e in &hostiles {
            commands.entity(e).despawn();
        }
        arena.last = None;
        return;
    };
    if arena.last == Some(sys) {
        return;
    }
    arena.last = Some(sys);
    // A new pack, a new bargain.
    tribute.paid = 0;
    for e in &hostiles {
        commands.entity(e).despawn();
    }
    for p in sim.0.world().pirates() {
        if p.docked_at() == Some(sys) {
            let (health, handling) = ship_stats(sim.0.world().registry(), p.ship);
            let nerve = ai::flee_threshold(sim.0.world().registry().ship(p.ship).hull);
            let e = commands
                .spawn((
                    Hostile(p.id),
                    Brain::default(),
                    Flight(Ship { position: corridor_pos(p.id.0), handling, ..default() }),
                    Combat(health),
                    Nerve(nerve),
                    FireCooldown(1.0 + (p.id.0 % 5) as f32 * 0.2),
                    // Staggered first missile so a wing doesn't volley together.
                    MissileBay(6.0 + (p.id.0 % 7) as f32 * 1.5),
                    Transform::from_translation(corridor_pos(p.id.0)),
                    Visibility::default(),
                ))
                .id();
            ships.attach(&mut commands, e, p.ship);
        }
    }
    let reg = sim.0.world().registry();
    let Some(ship) = reg.ship_id("core:pirate") else {
        return;
    };
    let (health, handling) = ship_stats(reg, ship);
    let nerve = ai::flee_threshold(reg.ship(ship).hull);
    for i in 0..practice.0 {
        // Ahead of the witchpoint, inside ENGAGE_RANGE, spread so they arrive
        // one or two at a time. Ids from the top of the range cannot collide
        // with sim patrol ids.
        let angle = i as f32 * 2.4;
        let pos = Vec3::new(angle.cos() * 1_500.0, angle.sin() * 900.0, -14_000.0 - i as f32 * 1_500.0);
        let e = commands
            .spawn((
                Hostile(PatrolId(u64::MAX - i as u64)),
                Practice,
                Brain::default(),
                Flight(Ship { position: pos, handling, ..default() }),
                Combat(health),
                Nerve(nerve),
                FireCooldown(1.0 + i as f32 * 0.3),
                MissileBay(8.0 + i as f32 * 1.5),
                Transform::from_translation(pos),
                Visibility::default(),
            ))
            .id();
        ships.attach(&mut commands, e, ship);
    }
}

/// (Re)spawn the current system's navy patrols as friendly allies on each jump,
/// mirroring [`manage_hostiles`]. They fight on the player's side (see `ally_ai`).
/// Allies are tougher than pirates so a navy presence is worth having at your
/// back. A downed ally stays down until you leave and return.
fn manage_allies(
    mut commands: Commands,
    sim: Res<Sim>,
    player: Res<PlayerState>,
    mut arena: ResMut<Arena>,
    ships: Res<ShipVisuals>,
    allies: Query<Entity, With<Ally>>,
) {
    let Some(sys) = player.system else {
        for e in &allies {
            commands.entity(e).despawn();
        }
        arena.allies_last = None;
        return;
    };
    if arena.allies_last == Some(sys) {
        return;
    }
    arena.allies_last = Some(sys);
    for e in &allies {
        commands.entity(e).despawn();
    }
    for p in sim.0.world().navy() {
        if p.docked_at() == Some(sys) {
            let (health, handling) = ship_stats(sim.0.world().registry(), p.ship);
            let nerve = ai::flee_threshold(sim.0.world().registry().ship(p.ship).hull);
            let e = commands
                .spawn((
                    Ally(p.id),
                    Brain::default(),
                    Flight(Ship { position: corridor_pos(p.id.0), handling, ..default() }),
                    Combat(health),
                    Nerve(nerve),
                    FireCooldown(0.8 + (p.id.0 % 5) as f32 * 0.2),
                    Transform::from_translation(corridor_pos(p.id.0)),
                    Visibility::default(),
                ))
                .id();
            ships.attach(&mut commands, e, p.ship);
        }
    }
}

/// One side's NPC gunnery and spacing.
struct Side {
    orbit_range: f32,
    cooldown: f32,
    damage: f32,
    faction: Faction,
}

const HOSTILE_SIDE: Side = Side { orbit_range: HOSTILE_ORBIT_RANGE, cooldown: 1.15, damage: 8.0, faction: Faction::Hostile };
const ALLY_SIDE: Side = Side { orbit_range: ALLY_ORBIT_RANGE, cooldown: 0.95, damage: 9.0, faction: Faction::Navy };
const CIVILIAN_SIDE: Side = Side { orbit_range: ALLY_ORBIT_RANGE, cooldown: f32::INFINITY, damage: 0.0, faction: Faction::Civilian };

/// A contact an NPC can target: entity, position, velocity.
type Contact = (Entity, Vec3, Vec3);

/// A contact fought only for its legal status (see [`ai::View::suspects`]).
type Suspect = (Contact, LegalStatus);

/// Everything one side's NPCs can see this frame.
struct Scene<'a> {
    enemies: &'a [Contact],
    suspects: &'a [Suspect],
    /// Cargo canisters (velocity unused).
    salvage: &'a [Contact],
    demands_met: bool,
}

impl Scene<'_> {
    fn find(&self, e: Entity) -> Option<Contact> {
        self.enemies
            .iter()
            .chain(self.suspects.iter().map(|s| &s.0))
            .chain(self.salvage)
            .find(|c| c.0 == e)
            .copied()
    }
}

/// What an NPC did this frame that its system must carry out.
enum Act {
    Nothing,
    Fire { origin: Vec3, dir: Vec3 },
    /// Reached this canister: remove it.
    Scoop(Entity),
    /// Reached the docking slot: leave the scene.
    Dock,
}

/// How close an NPC must fly to a canister to scoop it. Wider than the
/// player's [`SCOOP_RADIUS`]: `ai::steer` has no fine approach.
const NPC_SCOOP_RADIUS: f32 = 620.0;
/// How close a trader must get to the slot to count as docked.
const NPC_DOCK_RADIUS: f32 = 1_240.0;
/// The docking slot's centre. The station rolls about `+Z`, so it is fixed.
const SLOT_POS: Vec3 = Vec3::new(STATION_POS.x, STATION_POS.y, STATION_POS.z + STATION_SCALE);

/// Fly one NPC for a frame under its role's priority tree, and report what it
/// did that the caller must carry out.
///
/// The tree runs only when [`ai::Mind::due`] says so; between decisions the
/// chosen behaviour is flown every frame. Ships turn at their hull's own rate
/// through [`Ship::step`], so they can be out-flown, not only out-shot.
#[allow(clippy::too_many_arguments)]
fn pilot_npc(
    tree: &[Priority],
    side: &Side,
    sense: f32,
    ship: &mut Ship,
    mind: &mut ai::Mind<Entity>,
    cooldown: &mut f32,
    health: &Health,
    nerve: f32,
    scene: &Scene,
    dt: f32,
) -> Act {
    let hull = health.hull_frac();
    if mind.due(dt, hull, |e| scene.find(e).is_some()) {
        let flat = |cs: &[Contact]| cs.iter().map(|c| (c.0, c.1)).collect::<Vec<_>>();
        let enemies = flat(scene.enemies);
        let salvage = flat(scene.salvage);
        let suspects: Vec<_> = scene.suspects.iter().map(|&((e, at, _), status)| (e, at, status)).collect();
        let view = ai::View {
            position: ship.position,
            hull_frac: hull,
            nerve,
            engage_range: ENGAGE_RANGE,
            enemies: &enemies,
            suspects: &suspects,
            attacker: mind.attacker().and_then(|e| scene.find(e)).map(|c| (c.0, c.1)),
            salvage: &salvage,
            demands_met: scene.demands_met,
        };
        mind.think(tree, &view);
    }
    let target = mind.target.and_then(|t| scene.find(t));
    *cooldown -= dt;

    let (aim, throttle, armed) = match (mind.behaviour, target) {
        (Behaviour::DestroyCurrentTarget, Some((_, at, _))) => {
            let dist = (at - ship.position).length();
            if dist > side.orbit_range {
                (at, 1.0, dist < HOSTILE_FIRE_RANGE)
            } else {
                // Orbiting makes the NPC a strafing target the player must lead.
                (ai::orbit_point(ship, at, sense, side.orbit_range), 0.7, true)
            }
        }
        // A fleeing ship does not shoot: that makes breaking off legible.
        (Behaviour::FleeCombat, Some((_, at, _))) => (ai::flee_point(ship, at, FLEE_DISTANCE), 1.0, false),
        (Behaviour::CollectSalvage, Some((can, at, _))) => {
            let dist = at.distance(ship.position);
            if dist < NPC_SCOOP_RADIUS {
                ship.step(&Controls::default(), dt);
                return Act::Scoop(can);
            }
            (at, if dist > 80.0 { 1.0 } else { 0.4 }, false)
        }
        (Behaviour::DockAtStation, _) => {
            let dist = SLOT_POS.distance(ship.position);
            if dist < NPC_DOCK_RADIUS {
                return Act::Dock;
            }
            (SLOT_POS, if dist > 400.0 { 1.0 } else { 0.5 }, false)
        }
        // Idle, or nothing to act on: coast and hold this stretch of the lane, so
        // the gauntlet `corridor_pos` lays out does not collapse into one clump.
        _ => {
            ship.step(&Controls::default(), dt);
            return Act::Nothing;
        }
    };
    ship.step(&ai::steer(ship, aim, throttle), dt);

    let Some((_, at, _)) = target else { return Act::Nothing };
    // Fixed forward lasers, as in Oolite: fire only when the nose ray would hit.
    let dir = ship.forward();
    if !armed || *cooldown > 0.0 || ray_hit(ship.position, dir, HOSTILE_FIRE_RANGE, at, LASER_HIT_RADIUS).is_none() {
        return Act::Nothing;
    }
    *cooldown = side.cooldown;
    Act::Fire { origin: ship.position, dir }
}

/// Pirates, flown by the `core:pirate` tree against the player and every ally.
/// A pack stops attacking once the player has jettisoned its cargo demand.
#[allow(clippy::type_complexity, clippy::too_many_arguments)]
fn hostile_ai(
    time: Res<Time>,
    mut commands: Commands,
    assets: Res<LaserAssets>,
    roles: Res<AiRoles>,
    sim: Res<Sim>,
    pstate: Res<PlayerState>,
    mut tribute: ResMut<Tribute>,
    player: Query<(Entity, &Flight), (With<PlayerShip>, Without<Hostile>, Without<Ally>)>,
    allies: Query<(Entity, &Flight), (With<Ally>, Without<Hostile>, Without<PlayerShip>)>,
    canisters: Query<(Entity, &Transform), (With<Cargo>, Without<Hostile>)>,
    mut hostiles: Query<(Entity, &mut Flight, &mut Transform, &mut FireCooldown, &mut Brain, &Hostile, &Combat, &Nerve)>,
) {
    let world = sim.0.world();
    let hold = world.hold_capacity(pstate.trader).unwrap_or(0);
    let government = pstate.system.map_or(7, |s| world.registry().system(s).government);
    tribute.demand = ai::cargo_demand(hold, government);

    let enemies: Vec<Contact> = player
        .iter()
        .chain(allies.iter())
        .map(|(e, f)| (e, f.0.position, f.0.velocity))
        .collect();
    let salvage: Vec<Contact> = canisters.iter().map(|(e, tf)| (e, tf.translation, Vec3::ZERO)).collect();
    let scene = Scene { enemies: &enemies, suspects: &[], salvage: &salvage, demands_met: tribute.paid >= tribute.demand };
    let mut scooped: Vec<Entity> = Vec::new();
    let dt = time.delta_secs();
    for (me, mut flight, mut tf, mut cd, mut brain, hostile, health, nerve) in &mut hostiles {
        // Circling sense alternates by id so a wing does not stack on one arc.
        let sense = if hostile.0 .0 % 2 == 0 { 1.0 } else { -1.0 };
        let act = pilot_npc(
            &roles.pirate, &HOSTILE_SIDE, sense, &mut flight.0, &mut brain.0, &mut cd.0,
            &health.0, nerve.0, &scene, dt,
        );
        tf.translation = flight.0.position;
        tf.rotation = flight.0.rotation;
        match act {
            Act::Fire { origin, dir } => spawn_laser(&mut commands, &assets, &assets.enemy, Laser {
                origin, dir, range: HOSTILE_FIRE_RANGE, damage: HOSTILE_SIDE.damage, width: NPC_LASER_WIDTH,
                faction: HOSTILE_SIDE.faction, shooter: me, shown: None,
            }),
            // Two pirates can reach one canister in the same frame.
            Act::Scoop(can) if !scooped.contains(&can) => {
                scooped.push(can);
                commands.entity(can).despawn();
            }
            _ => {}
        }
    }
}

/// Navy ships, flown by the `core:navy` tree: against every hostile, and
/// against the player when their bounty makes them wanted.
#[allow(clippy::type_complexity, clippy::too_many_arguments)]
fn ally_ai(
    time: Res<Time>,
    mut commands: Commands,
    assets: Res<LaserAssets>,
    roles: Res<AiRoles>,
    rap: Res<Rap>,
    player: Query<(Entity, &Flight), (With<PlayerShip>, Without<Hostile>, Without<Ally>)>,
    hostiles: Query<(Entity, &Flight), (With<Hostile>, Without<Ally>, Without<PlayerShip>)>,
    mut allies: Query<
        (Entity, &mut Flight, &mut Transform, &mut FireCooldown, &mut Brain, &Ally, &Combat, &Nerve),
        Without<Hostile>,
    >,
) {
    let enemies: Vec<Contact> = hostiles.iter().map(|(e, f)| (e, f.0.position, f.0.velocity)).collect();
    let suspects: Vec<Suspect> =
        player.iter().map(|(e, f)| ((e, f.0.position, f.0.velocity), rap.status())).collect();
    let scene = Scene { enemies: &enemies, suspects: &suspects, salvage: &[], demands_met: false };
    let dt = time.delta_secs();
    for (me, mut flight, mut tf, mut cd, mut brain, ally, health, nerve) in &mut allies {
        let sense = if ally.0 .0 % 2 == 0 { 1.0 } else { -1.0 };
        let act = pilot_npc(
            &roles.navy, &ALLY_SIDE, sense, &mut flight.0, &mut brain.0, &mut cd.0,
            &health.0, nerve.0, &scene, dt,
        );
        tf.translation = flight.0.position;
        tf.rotation = flight.0.rotation;
        if let Act::Fire { origin, dir } = act {
            spawn_laser(&mut commands, &assets, &assets.ally, Laser {
                origin, dir, range: HOSTILE_FIRE_RANGE, damage: ALLY_SIDE.damage, width: NPC_LASER_WIDTH,
                faction: ALLY_SIDE.faction, shooter: me, shown: None,
            });
        }
    }
}

/// Unarmed sim traders, flown by the `core:trader` tree: they head for the
/// station and run from whoever shoots them. Docking removes them locally.
#[allow(clippy::type_complexity)]
fn trader_ai(
    time: Res<Time>,
    mut commands: Commands,
    roles: Res<AiRoles>,
    threats: Query<(Entity, &Flight), (Or<(With<PlayerShip>, With<Hostile>)>, Without<Civilian>)>,
    mut traders: Query<(Entity, &mut Flight, &mut Transform, &mut Brain, &Civilian, &Combat, &Nerve)>,
) {
    let enemies: Vec<Contact> = threats.iter().map(|(e, f)| (e, f.0.position, f.0.velocity)).collect();
    let scene = Scene { enemies: &enemies, suspects: &[], salvage: &[], demands_met: false };
    let dt = time.delta_secs();
    for (me, mut flight, mut tf, mut brain, civ, health, nerve) in &mut traders {
        let sense = if civ.0 .0 % 2 == 0 { 1.0 } else { -1.0 };
        let mut unarmed = f32::INFINITY;
        let act = pilot_npc(
            &roles.trader, &CIVILIAN_SIDE, sense, &mut flight.0, &mut brain.0, &mut unarmed,
            &health.0, nerve.0, &scene, dt,
        );
        tf.translation = flight.0.position;
        tf.rotation = flight.0.rotation;
        if let Act::Dock = act {
            commands.entity(me).despawn();
        }
    }
}

fn switch_weapon(
    keys: Res<ButtonInput<KeyCode>>,
    cockpit: Res<Cockpit>,
    outfit: Res<Outfit>,
    mut weapon: ResMut<PlayerWeapon>,
) {
    // Cycle only over mounts that are actually fitted, so `Tab` never selects a
    // laser the pilot has not bought. Mount 0 is always fitted, so the list is
    // never empty and this always terminates.
    let fitted: Vec<usize> = outfit.mounts().collect();
    if !cockpit.docked && keys.just_pressed(KeyCode::Tab) {
        let here = fitted.iter().position(|m| *m == weapon.0).unwrap_or(0);
        weapon.0 = fitted[(here + 1) % fitted.len()];
    }
    // A weapon sold back while docked must not stay selected.
    if !fitted.contains(&weapon.0) {
        weapon.0 = fitted[0];
    }
}

/// Fire the player's selected weapon while `A` is held (unless docked). Multi-ray
/// weapons fan their rays across a small spread about the ship's up axis.
#[allow(clippy::too_many_arguments)]
fn player_fire(
    time: Res<Time>,
    keys: Res<ButtonInput<KeyCode>>,
    cockpit: Res<Cockpit>,
    weapon: Res<PlayerWeapon>,
    lock: Res<LockInfo>,
    mut heat: ResMut<LaserHeat>,
    mut energy: ResMut<Energy>,
    sfx: Res<Sfx>,
    mut commands: Commands,
    assets: Res<LaserAssets>,
    mut q: Query<(Entity, &Flight, &mut FireCooldown), With<PlayerShip>>,
) {
    let Ok((me, flight, mut cd)) = q.single_mut() else {
        return;
    };
    cd.0 -= time.delta_secs();
    let w = &WEAPONS[weapon.0];
    // A laser fires only if it is not overheated (Oolite laser temperature).
    if cockpit.docked || !keys.pressed(KeyCode::KeyA) || cd.0 > 0.0 || !heat.0.can_fire() {
        return;
    }
    // And only if the bank can pay for it. Heat limits how long you may hold the
    // trigger; energy limits how much you can afford to shoot at all, because the
    // same bank is paying for your shields (REVIEW.md 3.8).
    if !energy.0.draw(w.energy) {
        return;
    }
    cd.0 = w.cooldown;
    heat.0.add(w.heat);
    play(&mut commands, if w.big { &sfx.cannon } else { &sfx.laser });
    let material = &assets.player[weapon.0];
    let width = if w.big { 2.0 * PLAYER_LASER_WIDTH } else { PLAYER_LASER_WIDTH };
    let up = flight.0.up();
    let nose = flight.0.forward();
    // A gimballed weapon tracks the locked target within its cone; a fixed
    // weapon (or one whose target is outside the arc) fires straight down the nose.
    let base = match (w.gimbal, lock.aim) {
        (Some(cone), Some(aim)) => gimbal_aim(nose, aim, cone).unwrap_or(nose),
        _ => nose,
    };
    for i in 0..w.rays {
        let offset = (i as f32 - (w.rays as f32 - 1.0) / 2.0) * w.spread;
        let dir = Quat::from_axis_angle(up, offset) * base;
        spawn_laser(&mut commands, &assets, material, Laser {
            origin: flight.0.position, dir, range: w.range, damage: w.damage, width,
            faction: Faction::Player, shooter: me, shown: None,
        });
    }
}

/// Dissipate the player laser's heat each frame (and clear an overheat cut-out
/// once it has cooled enough to come back online).
fn cool_laser(time: Res<Time>, mut heat: ResMut<LaserHeat>) {
    heat.0.cool(LASER_COOL_RATE, time.delta_secs());
}

/// Spawn a homing missile at `pos` flying along `dir` toward `target`.
fn spawn_missile(
    commands: &mut Commands,
    assets: &MissileAssets,
    pos: Vec3,
    dir: Vec3,
    target: Entity,
    faction: u8,
    shooter: Entity,
) {
    let material = if faction == 0 { assets.player.clone() } else { assets.enemy.clone() };
    let dir = dir.normalize_or_zero();
    commands.spawn((
        Mesh3d(assets.mesh.clone()),
        MeshMaterial3d(material),
        // The capsule's long axis is +Y; point it along the flight direction.
        Transform::from_translation(pos)
            .with_rotation(Quat::from_rotation_arc(Vec3::Y, dir)),
        Missile { target, vel: dir * MISSILE_SPEED, faction, shooter, ttl: MISSILE_TTL },
    ));
}

/// Fire a homing missile at the locked target with `M` (limited stores, refilled
/// on docking). Requires a lock — the missile needs something to chase.
#[allow(clippy::too_many_arguments)]
fn fire_missile(
    time: Res<Time>,
    keys: Res<ButtonInput<KeyCode>>,
    cockpit: Res<Cockpit>,
    locked: Res<LockedTarget>,
    assets: Res<MissileAssets>,
    outfit: Res<Outfit>,
    mut store: ResMut<PlayerMissile>,
    mut commands: Commands,
    player: Query<(Entity, &Flight), With<PlayerShip>>,
) {
    store.cooldown = (store.cooldown - time.delta_secs()).max(0.0);
    // No rack, no missiles. The stores are also clamped to what the fitted rack
    // holds, so selling a rack does not leave phantom ordnance behind.
    store.ammo = store.ammo.min(outfit.missile_capacity);
    if cockpit.docked || outfit.missile_capacity == 0 || !keys.just_pressed(KeyCode::KeyM) {
        return;
    }
    let Some(target) = locked.0 else { return };
    if store.ammo == 0 || store.cooldown > 0.0 {
        return;
    }
    let Ok((me, flight)) = player.single() else { return };
    store.ammo -= 1;
    store.cooldown = MISSILE_COOLDOWN;
    let dir = flight.0.forward();
    spawn_missile(&mut commands, &assets, flight.0.position + dir * 80.0, dir, target, 0, me);
}

/// Hostiles occasionally loose a homing missile at the player, so ECM earns its
/// keep. Each launcher fires on its own stagger; out of range it just retries.
#[allow(clippy::type_complexity)]
fn enemy_missiles(
    time: Res<Time>,
    assets: Res<MissileAssets>,
    mut commands: Commands,
    player: Query<(Entity, &Transform), (With<PlayerShip>, Without<Hostile>)>,
    mut bays: Query<(Entity, &Transform, &mut MissileBay), With<Hostile>>,
) {
    let Ok((pe, ptf)) = player.single() else { return };
    let dt = time.delta_secs();
    for (me, tf, mut bay) in &mut bays {
        bay.0 -= dt;
        if bay.0 > 0.0 {
            continue;
        }
        let to = ptf.translation - tf.translation;
        if to.length() < MISSILE_LAUNCH_RANGE {
            bay.0 = 11.0; // reload
            let dir = to.normalize_or_zero();
            spawn_missile(&mut commands, &assets, tf.translation + dir * 80.0, dir, pe, 1, me);
        } else {
            bay.0 = 2.0; // out of range: check again soon
        }
    }
}

/// Steer every missile toward its target and detonate on proximity (a big warhead
/// hit). A missile whose target is gone coasts until its timer runs out.
#[allow(clippy::type_complexity)]
fn missile_homing(
    time: Res<Time>,
    cockpit: Res<Cockpit>,
    pstate: Res<PlayerState>,
    mut commands: Commands,
    exp: Res<ExplosionAssets>,
    mut missiles: Query<(Entity, &mut Transform, &mut Missile)>,
    mut targets: Query<(&Transform, &Flight, &mut Combat, Option<&mut Brain>), Without<Missile>>,
) {
    // Docked or between systems: clear missiles in flight (the local fight ends).
    if cockpit.docked || pstate.system.is_none() {
        for (me, _, _) in &missiles {
            commands.entity(me).despawn();
        }
        return;
    }
    let dt = time.delta_secs();
    for (me, mut mtf, mut missile) in &mut missiles {
        missile.ttl -= dt;
        if missile.ttl <= 0.0 {
            commands.entity(me).despawn();
            continue;
        }
        if let Ok((ttf, tflight, mut thp, brain)) = targets.get_mut(missile.target) {
            let vel = home_missile(
                mtf.translation,
                missile.vel,
                ttf.translation,
                tflight.0.velocity,
                MISSILE_SPEED,
                MISSILE_TURN,
                dt,
            );
            missile.vel = vel;
            mtf.translation += vel * dt;
            if vel != Vec3::ZERO {
                mtf.rotation = Quat::from_rotation_arc(Vec3::Y, vel.normalize());
            }
            if mtf.translation.distance(ttf.translation) < MISSILE_HIT_RADIUS {
                thp.0.take_damage(MISSILE_DAMAGE);
                if let Some(mut b) = brain {
                    b.0.attacked_by(missile.shooter);
                }
                spawn_explosion(&mut commands, &exp, mtf.translation);
                commands.entity(me).despawn();
            }
        } else {
            let vel = missile.vel;
            mtf.translation += vel * dt;
        }
    }
}

/// Fire ECM with `E` (on a cooldown): detonate every incoming (hostile) missile at
/// once — the Oolite counter to a missile lock.
#[allow(clippy::too_many_arguments)]
fn ecm(
    time: Res<Time>,
    keys: Res<ButtonInput<KeyCode>>,
    cockpit: Res<Cockpit>,
    exp: Res<ExplosionAssets>,
    outfit: Res<Outfit>,
    mut energy: ResMut<Energy>,
    mut state: ResMut<Ecm>,
    mut commands: Commands,
    missiles: Query<(Entity, &Transform, &Missile)>,
) {
    let dt = time.delta_secs();
    state.cooldown = (state.cooldown - dt).max(0.0);
    state.flash = (state.flash - dt).max(0.0);
    if cockpit.docked || !outfit.ecm || !keys.just_pressed(KeyCode::KeyE) || state.cooldown > 0.0 {
        return;
    }
    // ECM is the bank's most expensive customer: surviving a missile is paid for
    // in the shields that were about to come back.
    if !energy.0.draw(ECM_ENERGY) {
        return;
    }
    state.cooldown = ECM_COOLDOWN;
    state.flash = 0.4;
    for (e, tf, m) in &missiles {
        if m.faction == 1 {
            spawn_explosion(&mut commands, &exp, tf.translation);
            commands.entity(e).despawn();
        }
    }
}

/// Drift and tumble cargo canisters, expire them, and clear them on jump/dock.
/// Seconds between jettisons. Longer than a sim tick, so the hold read here
/// already reflects the previous `Command::Jettison`.
const JETTISON_COOLDOWN: f32 = 0.5;

/// `D` dumps one unit of the cheapest good in the hold as a canister behind
/// the ship (Oolite's dump-cargo key). Each unit counts toward the [`Tribute`]
/// pirates here demand.
#[allow(clippy::too_many_arguments)]
fn jettison(
    time: Res<Time>,
    keys: Res<ButtonInput<KeyCode>>,
    cockpit: Res<Cockpit>,
    pstate: Res<PlayerState>,
    mut sim: ResMut<Sim>,
    mut tribute: ResMut<Tribute>,
    cargo_assets: Res<CargoAssets>,
    mut commands: Commands,
    player: Query<&Flight, With<PlayerShip>>,
) {
    tribute.cooldown -= time.delta_secs();
    if cockpit.docked || pstate.system.is_none() || tribute.cooldown > 0.0 || !keys.just_pressed(KeyCode::KeyD) {
        return;
    }
    let Ok(flight) = player.single() else { return };
    let cheapest = {
        let world = sim.0.world();
        let reg = world.registry();
        world
            .traders()
            .iter()
            .find(|t| t.id == pstate.trader)
            .and_then(|t| {
                t.cargo
                    .iter()
                    .filter(|(_, q)| **q > 0)
                    .min_by_key(|(c, _)| (reg.commodity(**c).base_price, c.0))
                    .map(|(c, _)| *c)
            })
    };
    let Some(commodity) = cheapest else { return };
    sim.0.queue_command(Command::Jettison { player: PLAYER, trader: pstate.trader, commodity, qty: 1 });
    tribute.paid += 1;
    tribute.cooldown = JETTISON_COOLDOWN;
    let back = -flight.0.forward();
    commands.spawn((
        Cargo { commodity, qty: 1, vel: back * 20.0, ttl: CARGO_TTL },
        Mesh3d(cargo_assets.mesh.clone()),
        MeshMaterial3d(cargo_assets.material.clone()),
        Transform::from_translation(flight.0.position + back * 190.0),
    ));
}

fn move_cargo(
    time: Res<Time>,
    cockpit: Res<Cockpit>,
    pstate: Res<PlayerState>,
    mut commands: Commands,
    mut q: Query<(Entity, &mut Transform, &mut Cargo)>,
) {
    if cockpit.docked || pstate.system.is_none() {
        for (e, _, _) in &q {
            commands.entity(e).despawn();
        }
        return;
    }
    let dt = time.delta_secs();
    for (e, mut tf, mut cargo) in &mut q {
        cargo.ttl -= dt;
        if cargo.ttl <= 0.0 {
            commands.entity(e).despawn();
            continue;
        }
        let v = cargo.vel;
        tf.translation += v * dt;
        cargo.vel *= (1.0 - 0.5 * dt).max(0.0);
        tf.rotate_local_y(1.4 * dt);
        tf.rotate_local_x(0.8 * dt);
    }
}

/// Scoop cargo canisters the player flies over into the hold, through the command
/// pipeline. The sim caps the amount by hold space; a full hold leaves the
/// canister drifting.
fn scoop_cargo(
    mut sim: ResMut<Sim>,
    pstate: Res<PlayerState>,
    cockpit: Res<Cockpit>,
    outfit: Res<Outfit>,
    mut commands: Commands,
    player: Query<&Transform, With<PlayerShip>>,
    mut canisters: Query<(Entity, &Transform, &mut Cargo)>,
) {
    // In Elite the cargo scoop is what turned a kill into a payday; without one
    // the canisters drift past and decay (REVIEW.md 3.2).
    if cockpit.docked || pstate.system.is_none() || !outfit.cargo_scoop {
        return;
    }
    let Ok(ptf) = player.single() else { return };

    // Free hold mass and every commodity's unit mass, read once before any
    // mutation. `Command::ScoopCargo` clamps to what fits and returns `Ok`, so a
    // client that queues more than that and despawns the canister destroys the
    // remainder silently. Compute what actually fits here instead, and leave the
    // rest of the canister drifting to be picked up after a sale.
    let (mut free_mass, unit_mass) = {
        let world = sim.0.world();
        let Some(t) = world.traders().iter().find(|t| t.is_player()) else {
            return;
        };
        let reg = world.registry();
        let used: u32 = t.cargo.iter().map(|(c, q)| q * reg.commodity(*c).unit_mass).sum();
        // Through `hold_capacity`, so a fitted cargo bay counts here exactly as it
        // does when the market decides what will fit.
        let free = world.hold_capacity(t.id).unwrap_or(0).saturating_sub(used);
        let masses: Vec<u32> = (0..reg.commodity_count() as u32)
            .map(|i| reg.commodity(CommodityId(i)).unit_mass.max(1))
            .collect();
        (free, masses)
    };

    for (e, tf, mut cargo) in &mut canisters {
        if free_mass == 0 {
            break;
        }
        if ptf.translation.distance(tf.translation) >= SCOOP_RADIUS {
            continue;
        }
        let mass = unit_mass[cargo.commodity.0 as usize];
        // Only claim what the hold can take. Several canisters can be in range in
        // one frame, so the running total is decremented locally — the commands
        // do not apply until the tick boundary.
        let take = cargo.qty.min(free_mass / mass);
        if take == 0 {
            continue;
        }
        sim.0.queue_command(Command::ScoopCargo {
            player: PLAYER,
            trader: pstate.trader,
            commodity: cargo.commodity,
            qty: take,
        });
        free_mass -= take * mass;
        cargo.qty -= take;
        if cargo.qty == 0 {
            commands.entity(e).despawn();
        }
    }
}

/// Resolve each new laser shot against the nearest ship on its ray that its
/// faction may hit ([`Faction::hits`]), draw it to the hit point, and expire
/// drawn shots.
#[allow(clippy::type_complexity)]
fn laser_hits(
    time: Res<Time>,
    mut commands: Commands,
    mut rap: ResMut<Rap>,
    sfx: Res<Sfx>,
    mut lasers: Query<(Entity, &mut Laser, &mut Transform, &mut Visibility), Without<Combat>>,
    mut targets: Query<(Entity, &Transform, &mut Combat, Has<Hostile>, Has<Ally>, Has<PlayerShip>, Has<Civilian>, Option<&mut Brain>)>,
) {
    /// Bounty added each time a player shot strikes the navy or a civilian —
    /// a crime that quickly makes a pilot wanted.
    const CRIME_PER_HIT: u32 = 6;

    let dt = time.delta_secs();
    let wanted = rap.status().is_wanted();
    let side = |hostile: bool, ally: bool, player: bool, civilian: bool| match (hostile, ally, player, civilian) {
        (true, ..) => Some(Faction::Hostile),
        (_, true, ..) => Some(Faction::Navy),
        (_, _, true, _) => Some(Faction::Player),
        (.., true) => Some(Faction::Civilian),
        _ => None,
    };
    for (le, mut laser, mut tf, mut vis) in &mut lasers {
        if let Some(left) = laser.shown.as_mut() {
            *left -= dt;
            if *left <= 0.0 {
                commands.entity(le).despawn();
            }
            continue;
        }
        let mut best: Option<(Entity, f32)> = None;
        for (e, tt, _, h, a, p, c, _) in &targets {
            let hittable = e != laser.shooter && side(h, a, p, c).is_some_and(|s| laser.faction.hits(s, wanted));
            let Some(d) = hittable.then(|| ray_hit(laser.origin, laser.dir, laser.range, tt.translation, LASER_HIT_RADIUS)).flatten() else {
                continue;
            };
            if best.is_none_or(|(_, b)| d < b) {
                best = Some((e, d));
            }
        }
        let reach = match best.and_then(|(e, d)| targets.get_mut(e).ok().map(|t| (t, d))) {
            Some(((_, _, mut hp, h, a, p, c, brain), d)) => {
                hp.0.take_damage(laser.damage);
                // Only the player's own hull makes a noise: every hit in a
                // skirmish would be a wall of sound.
                if p {
                    play(&mut commands, &sfx.hit);
                }
                if side(h, a, p, c).is_some_and(|s| laser.faction.is_crime(s)) {
                    rap.bounty += CRIME_PER_HIT;
                }
                if let Some(mut b) = brain {
                    b.0.attacked_by(laser.shooter);
                }
                d
            }
            None => laser.range,
        };
        *tf = Transform::from_translation(laser.origin + laser.dir * (reach * 0.5))
            .with_rotation(Quat::from_rotation_arc(Vec3::Z, laser.dir))
            .with_scale(Vec3::new(laser.width, laser.width, reach));
        *vis = Visibility::Visible;
        laser.shown = Some(LASER_SHOW);
    }
}

/// Regenerate shields each frame.
fn regen_shields(
    time: Res<Time>,
    mut energy: ResMut<Energy>,
    mut player: Query<&mut Combat, With<PlayerShip>>,
    mut others: Query<&mut Combat, Without<PlayerShip>>,
) {
    let dt = time.delta_secs();
    // The player's shield is funded out of the one bank, so whatever the lasers
    // just drew is shield that does not come back. The bank recharges first, then
    // pays for as much recovery as it can afford.
    energy.0.regen(dt);
    if let Ok(mut c) = player.single_mut() {
        let restored = energy.0.afford_shield(c.0.shield_regen, dt);
        c.0.shield = (c.0.shield + restored).min(c.0.max_shield);
    }
    // NPCs keep the plain rule: giving every hostile a bank to manage would be
    // simulation the player cannot see.
    for mut c in &mut others {
        c.0.regen(dt);
    }
}

/// Remove destroyed hostiles (with an explosion) and report each kill to the sim
/// (removes the pirate, pays the bounty). If the player is destroyed, blow it up,
/// report it (the sim destroys the trader and pays insurance), and heal for the
/// sim-driven respawn.
#[allow(clippy::type_complexity)] // an irreducible Bevy query filter (disjoint from hostiles)
#[allow(clippy::too_many_arguments)]
fn cull_dead(
    mut commands: Commands,
    mut sim: ResMut<Sim>,
    mut rating: ResMut<CombatRating>,
    mut energy: ResMut<Energy>,
    sfx: Res<Sfx>,
    pstate: Res<PlayerState>,
    exp: Res<ExplosionAssets>,
    cargo_assets: Res<CargoAssets>,
    hostiles: Query<(Entity, &Combat, &Hostile, &Transform, Has<Practice>)>,
    allies: Query<(Entity, &Combat, &Transform), (With<Ally>, Without<Hostile>, Without<PlayerShip>)>,
    civilians: Query<(Entity, &Combat, &Transform, &Civilian), (Without<Hostile>, Without<PlayerShip>)>,
    mut player: Query<(&mut Combat, &Transform), (With<PlayerShip>, Without<Hostile>)>,
) {
    let commodities = sim.0.world().registry().commodity_count().max(1) as u64;
    for (e, c, h, tf, practice) in &hostiles {
        if !c.0.alive() {
            spawn_explosion(&mut commands, &exp, tf.translation);
            play(&mut commands, &sfx.explosion);
            commands.entity(e).despawn();
            if practice {
                continue;
            }
            // The ladder counts exactly the kills the sim credits the player with
            // — the same ones that pay a bounty — so the title and the bank
            // account never disagree about what happened.
            rating.0.record_kill();
            // A new title is the one moment this game has to celebrate.
            if rating.0.promoted_by_last_kill() {
                play(&mut commands, &sfx.promote);
            }
            sim.0.queue_command(Command::DestroyedPirate {
                player: PLAYER,
                trader: pstate.trader,
                pirate: h.0,
            });
            // Spill loot: a canister or two, deterministic from the pirate id so a
            // fixed seed replays identically.
            let id = h.0 .0;
            let drops = 1 + (id % 2);
            for k in 0..drops {
                let seed = id.wrapping_add(k * 7);
                let commodity = CommodityId((seed % commodities) as u32);
                let qty = 1 + (seed % 3) as u32;
                let angle = (seed % 8) as f32 / 8.0 * TAU;
                let offset = Vec3::new(angle.cos() * 62.0, ((seed % 3) as f32 - 1.0) * 46.0, angle.sin() * 62.0);
                commands.spawn((
                    Cargo { commodity, qty, vel: offset.normalize_or_zero() * 15.0, ttl: CARGO_TTL },
                    Mesh3d(cargo_assets.mesh.clone()),
                    MeshMaterial3d(cargo_assets.material.clone()),
                    Transform::from_translation(tf.translation + offset),
                ));
            }
        }
    }
    // A downed ally is a local casualty only: it despawns and flashes, but the
    // report never reaches the sim — the determinism firewall keeps the flight
    // layer authoritative solely for the *player's* outcomes, and the sim manages
    // its own navy attrition. The ally reappears if the player leaves and returns.
    for (e, c, tf) in &allies {
        if !c.0.alive() {
            spawn_explosion(&mut commands, &exp, tf.translation);
            commands.entity(e).despawn();
        }
    }
    // A destroyed trader is a local casualty, like an ally: no rating, no
    // report to the sim. Its spilled cargo is real, which is why it was shot.
    for (e, c, tf, civ) in &civilians {
        if !c.0.alive() {
            spawn_explosion(&mut commands, &exp, tf.translation);
            play(&mut commands, &sfx.explosion);
            commands.entity(e).despawn();
            let seed = civ.0 .0;
            for k in 0..2 {
                let seed = seed.wrapping_add(k * 13);
                let angle = (seed % 8) as f32 / 8.0 * TAU;
                let offset = Vec3::new(angle.cos() * 62.0, 0.0, angle.sin() * 62.0);
                commands.spawn((
                    Cargo {
                        commodity: CommodityId((seed % commodities) as u32),
                        qty: 1 + (seed % 3) as u32,
                        vel: offset.normalize_or_zero() * 15.0,
                        ttl: CARGO_TTL,
                    },
                    Mesh3d(cargo_assets.mesh.clone()),
                    MeshMaterial3d(cargo_assets.material.clone()),
                    Transform::from_translation(tf.translation + offset),
                ));
            }
        }
    }
    if let Ok((mut c, tf)) = player.single_mut() {
        if !c.0.alive() {
            spawn_explosion(&mut commands, &exp, tf.translation);
            play(&mut commands, &sfx.explosion);
            // Heal to the hull the player actually flies, before reporting the loss
            // — the ship id is read while the trader still exists.
            let fresh = sim
                .0
                .world()
                .traders()
                .iter()
                .find(|t| t.id == pstate.trader)
                .map(|t| player_health(sim.0.world().registry(), t.ship));
            sim.0.queue_command(Command::TraderDestroyed { player: PLAYER, trader: pstate.trader });
            // Position resets when the sim respawns the trader.
            if let Some(h) = fresh {
                c.0 = h;
            }
            // A replacement ship arrives with a full bank, like a full hull.
            energy.0.level = energy.0.capacity;
        }
    }
}

/// Spawn an explosion at `pos`: a growing central flash and a burst of fragments
/// flying out in a fixed spherical spread (deterministic, no RNG).
fn spawn_explosion(commands: &mut Commands, assets: &ExplosionAssets, pos: Vec3) {
    commands.spawn((
        Mesh3d(assets.flash_mesh.clone()),
        MeshMaterial3d(assets.flash_mat.clone()),
        Transform::from_translation(pos).with_scale(Vec3::splat(12.0)),
        Explosion { age: 0.0, max: 0.45 },
    ));
    for dir in fibonacci_sphere(12) {
        commands.spawn((
            Mesh3d(assets.frag_mesh.clone()),
            MeshMaterial3d(assets.frag_mat.clone()),
            Transform::from_translation(pos),
            Fragment { vel: dir * 1_300.0, ttl: 0.7 },
        ));
    }
}

/// Grow each explosion flash and despawn it at the end of its life.
fn animate_flashes(
    time: Res<Time>,
    mut commands: Commands,
    mut q: Query<(Entity, &mut Transform, &mut Explosion)>,
) {
    let dt = time.delta_secs();
    for (e, mut tf, mut ex) in &mut q {
        ex.age += dt;
        let t = (ex.age / ex.max).min(1.0);
        tf.scale = Vec3::splat(12.0 + t * 190.0);
        if ex.age >= ex.max {
            commands.entity(e).despawn();
        }
    }
}

/// Fly explosion fragments outward and despawn them at the end of their life.
fn animate_fragments(
    time: Res<Time>,
    mut commands: Commands,
    mut q: Query<(Entity, &mut Transform, &mut Fragment)>,
) {
    let dt = time.delta_secs();
    for (e, mut tf, mut fr) in &mut q {
        tf.translation += fr.vel * dt;
        fr.ttl -= dt;
        if fr.ttl <= 0.0 {
            commands.entity(e).despawn();
        }
    }
}

/// A stable position for an agent in the witchpoint -> station corridor, by id.
///
/// Agents are strung out *along* the lane rather than clustered at the arrival
/// point, so an inbound cruise meets them one at a time — that is what turns the
/// crossing into a gauntlet instead of a commute. Lateral offsets are kept well
/// inside [`MASS_LOCK_RANGE`], so a raider near the axis genuinely drops you out
/// of torus as you come past, and both ends of the lane are left clear (you never
/// arrive on top of one, and the station's approach stays open).
///
/// Position is a pure function of the id, so agents hold still between frames and
/// a fixed seed lays a system out identically every run.
fn corridor_pos(id: u64) -> Vec3 {
    // Distinct moduli, so the three components do not correlate into a lattice.
    let t = 0.12 + (id % 17) as f32 / 17.0 * 0.74;
    let angle = (id % 24) as f32 / 24.0 * TAU;
    let radius = 2_200.0 + (id % 5) as f32 * 1_900.0;
    Vec3::new(
        angle.cos() * radius,
        ((id % 7) as f32 - 3.0) * 930.0,
        -t * STATION_DISTANCE + angle.sin() * radius,
    )
}

fn read_controls(keys: &ButtonInput<KeyCode>) -> Controls {
    let axis = |neg: KeyCode, pos: KeyCode| (keys.pressed(pos) as i32 - keys.pressed(neg) as i32) as f32;
    // Oolite's scheme: roll on the left/right arrows, pitch on up/down (flight-sim
    // sense, so up-arrow noses down), yaw on the comma/period keys. Thrust comes
    // from the held throttle (see `fly`), not the keys.
    Controls {
        thrust: 0.0,
        pitch: axis(KeyCode::ArrowUp, KeyCode::ArrowDown),
        yaw: axis(KeyCode::Period, KeyCode::Comma),
        roll: axis(KeyCode::ArrowRight, KeyCode::ArrowLeft),
    }
}

/// Slew the held throttle: `W` raises it, `S` lowers it, `X` cuts it to a dead
/// stop. Held between frames so the ship keeps its speed hands-off.
fn throttle_input(
    time: Res<Time>,
    keys: Res<ButtonInput<KeyCode>>,
    cockpit: Res<Cockpit>,
    pstate: Res<PlayerState>,
    mut throttle: ResMut<Throttle>,
    ship: Query<&Flight, With<PlayerShip>>,
) {
    if cockpit.docked || pstate.system.is_none() {
        throttle.0.stop();
        return;
    }
    if keys.just_pressed(KeyCode::KeyX) {
        throttle.0.stop();
    }
    // Oolite's speed keys change speed at the hull's thrust, so the setpoint
    // slews at the same rate the ship can follow.
    let rate = ship.single().map_or(0.5, |f| f.0.handling.accel / f.0.handling.max_speed.max(1.0));
    let up = keys.pressed(KeyCode::KeyW) as i32 - keys.pressed(KeyCode::KeyS) as i32;
    throttle.0.step(up, rate, time.delta_secs());
}

#[allow(clippy::too_many_arguments, clippy::type_complexity)]
fn fly(
    time: Res<Time>,
    keys: Res<ButtonInput<KeyCode>>,
    cockpit: Res<Cockpit>,
    pstate: Res<PlayerState>,
    throttle: Res<Throttle>,
    outfit: Res<Outfit>,
    mut fuel: ResMut<Fuel>,
    mut input: ResMut<FlightInput>,
    hostiles: Query<&Transform, (With<Hostile>, Without<PlayerShip>)>,
    allies: Query<(&Transform, &Brain), (With<Ally>, Without<PlayerShip>)>,
    mut q: Query<(Entity, &mut Flight, &mut Transform), (With<PlayerShip>, Without<Hostile>, Without<Ally>)>,
) {
    // Docked, or between systems (jumping / destroyed): the ship is parked.
    let frozen = cockpit.docked || pstate.system.is_none();
    let mut controls = if frozen { Controls::default() } else { read_controls(&keys) };
    // Drive thrust from the held throttle so the ship holds a set speed.
    controls.thrust = if frozen { 0.0 } else { throttle.0.level };
    // Publish the attitude input for the HUD roll/pitch indicators.
    input.roll = controls.roll;
    input.pitch = controls.pitch;
    let dt = time.delta_secs();

    let held = !frozen && keys.pressed(KeyCode::KeyJ);
    let injecting = !frozen && outfit.injectors && keys.pressed(KeyCode::KeyI);

    for (me, mut flight, mut tf) in &mut q {
        flight.0.step(&controls, dt);

        // Mass-lock: the torus drive cuts out near anything worth stopping for —
        // a hostile (so the corridor is a gauntlet you cannot simply hold `J`
        // through) or the station itself (so you decelerate into the dock instead
        // of arriving at 11 km/s). Proximity, not mere presence: over a corridor
        // this long, "any hostile in the system" would forbid the drive outright.
        //
        // The drive is free. That is Oolite's torus drive; its fuel-burning
        // injectors are a separate combat boost, and become a purchase once
        // equipment exists (see REVIEW.md P0.2).
        let lock_sq = MASS_LOCK_RANGE * MASS_LOCK_RANGE;
        // Police hunting the player lock it too, or a fugitive could torus away.
        let near = |at: Vec3| flight.0.position.distance_squared(at) < lock_sq;
        let mass_locked = near(STATION_POS)
            || hostiles.iter().any(|h| near(h.translation))
            || allies.iter().any(|(a, brain)| brain.0.attacking(me) && near(a.translation));
        let engaged = held && !mass_locked;
        // Torus and injectors replace engine speed rather than add to it.
        let max = flight.0.handling.max_speed;
        let fwd = flight.0.forward();
        let speed = flight.0.speed;
        if engaged {
            flight.0.position += fwd * (TORUS_FACTOR * max - speed) * dt;
        }

        // Fuel injectors: the combat boost, which unlike the torus drive works
        // while mass-locked and costs fuel. Held on `I`, and only with the
        // injectors fitted and fuel in the tank.
        let burning = injecting && !engaged && fuel.0 > 0.0;
        if burning {
            flight.0.position += fwd * (INJECTOR_FACTOR * max - speed) * dt;
            fuel.0 = (fuel.0 - nav::INJECTOR_BURN * dt).max(0.0);
        }
        input.torus = engaged;
        input.mass_locked = mass_locked;
        input.injectors = burning;

        tf.translation = flight.0.position;
        tf.rotation = flight.0.rotation;
    }
}

fn follow_camera(
    player: Query<&Transform, (With<PlayerShip>, Without<ChaseCamera>)>,
    mut camera: Query<&mut Transform, With<ChaseCamera>>,
) {
    let (Ok(p), Ok(mut c)) = (player.single(), camera.single_mut()) else {
        return;
    };
    let target = p.translation + p.rotation * Vec3::new(0.0, 108.0, 465.0);
    c.translation = c.translation.lerp(target, 0.2);
    let look = p.translation + p.rotation * Vec3::new(0.0, 0.0, -310.0);
    c.look_at(look, p.rotation * Vec3::Y);
}

/// Wrap each dust speck that leaves the cube around the camera to the opposite
/// face, so the field is unbounded and every speck passes the camera.
fn space_dust(
    camera: Query<&Transform, (With<ChaseCamera>, Without<Dust>)>,
    mut dust: Query<&mut Transform, With<Dust>>,
) {
    let Ok(cam) = camera.single() else {
        return;
    };
    let size = Vec3::splat(2.0 * DUST_HALF_EXTENT);
    for mut tf in &mut dust {
        let rel = tf.translation - cam.translation + Vec3::splat(DUST_HALF_EXTENT);
        tf.translation = cam.translation + rel.rem_euclid(size) - Vec3::splat(DUST_HALF_EXTENT);
    }
}

/// Target lock and gunnery aids. `T` cycles the locked hostile (nearest first),
/// `R` clears it. Each frame this validates the lock, paints the reticle on the
/// locked ship, and fills [`LockInfo`] for the HUD. Lasers hit instantly, so a
/// fixed weapon hits when the nose is on the target itself.
#[allow(clippy::type_complexity, clippy::too_many_arguments)]
fn targeting(
    keys: Res<ButtonInput<KeyCode>>,
    weapon: Res<PlayerWeapon>,
    cockpit: Res<Cockpit>,
    pstate: Res<PlayerState>,
    mut locked: ResMut<LockedTarget>,
    mut info: ResMut<LockInfo>,
    player_q: Query<
        (&Transform, &Flight),
        (With<PlayerShip>, Without<Hostile>, Without<TargetReticle>),
    >,
    hostiles: Query<
        (Entity, &Transform, &Flight, &Combat),
        (With<Hostile>, Without<PlayerShip>, Without<TargetReticle>),
    >,
    mut reticle: Query<
        (&mut Transform, &mut Visibility),
        (With<TargetReticle>, Without<PlayerShip>, Without<Hostile>),
    >,
) {
    *info = LockInfo::default();
    let mut hide_all = || {
        for (_, mut v) in &mut reticle {
            *v = Visibility::Hidden;
        }
    };

    let Ok((ptf, pflight)) = player_q.single() else {
        hide_all();
        return;
    };
    if cockpit.docked || pstate.system.is_none() {
        locked.0 = None;
        hide_all();
        return;
    }

    // Contacts, nearest first, so cycling walks outward from the closest threat.
    let mut contacts: Vec<(Entity, Vec3, Vec3, f32, f32)> = hostiles
        .iter()
        .map(|(e, tf, f, c)| (e, tf.translation, f.0.velocity, c.0.hull_frac(), c.0.shield_frac()))
        .collect();
    let ppos = ptf.translation;
    contacts.sort_by(|a, b| {
        ppos.distance_squared(a.1).total_cmp(&ppos.distance_squared(b.1))
    });
    let entities: Vec<Entity> = contacts.iter().map(|c| c.0).collect();
    let positions: Vec<Vec3> = contacts.iter().map(|c| c.1).collect();

    // Lock input.
    if keys.just_pressed(KeyCode::KeyR) {
        locked.0 = None;
    }
    if keys.just_pressed(KeyCode::KeyT) {
        let cur = locked.0.and_then(|e| entities.iter().position(|&x| x == e));
        locked.0 = match cur {
            Some(_) => cycle(cur, entities.len()).map(|i| entities[i]),
            None => nearest(ppos, &positions).map(|i| entities[i]),
        };
    }
    // Drop a stale lock (target destroyed or out of this system).
    if let Some(e) = locked.0 {
        if !entities.contains(&e) {
            locked.0 = None;
        }
    }

    let Some(target) = locked.0.and_then(|e| contacts.iter().find(|c| c.0 == e)) else {
        hide_all();
        return;
    };
    let (_, tpos, tvel, thull_frac, tshield_frac) = *target;

    // Reticle on the target itself.
    for (mut tf, mut v) in &mut reticle {
        tf.translation = tpos;
        *v = Visibility::Visible;
    }

    let los = tpos - ppos;
    let range = los.length();
    let closing = if range > 1e-3 {
        (pflight.0.velocity - tvel).dot(los / range)
    } else {
        0.0
    };
    info.locked = true;
    info.range = range;
    info.hull_frac = thull_frac;
    info.shield_frac = tshield_frac;
    info.closing = closing;
    let w = &WEAPONS[weapon.0];
    let nose = pflight.0.forward();
    let aim = (range > 1e-3).then(|| los / range);
    info.in_range = range <= w.range;
    info.on_target = ray_hit(ppos, nose, w.range, tpos, LASER_HIT_RADIUS).is_some();
    info.aim = aim;
    info.gimbal_locked = match (w.gimbal, aim) {
        (Some(cone), Some(a)) => info.in_range && gimbal_aim(nose, a, cone).is_some(),
        _ => false,
    };
}

/// Everything the HUD reads about the pilot's own state, bundled.
///
/// Bevy caps a system at sixteen parameters and the instrument panel had outgrown
/// it: the cockpit now carries an outfit, a rating, an approach and a scan on top
/// of what it always had. Grouping them is also honest about what they are — one
/// pilot's status, not nine unrelated resources.
#[derive(SystemParam)]
struct PilotStatus<'w> {
    weapon: Res<'w, PlayerWeapon>,
    missiles: Res<'w, PlayerMissile>,
    ecm: Res<'w, Ecm>,
    rap: Res<'w, Rap>,
    fuel: Res<'w, Fuel>,
    outfit: Res<'w, Outfit>,
    approach: Res<'w, Approach>,
    rating: Res<'w, CombatRating>,
    scan: Res<'w, Scan>,
    tribute: Res<'w, Tribute>,
}

#[allow(clippy::too_many_arguments)]
fn update_hud(
    sim: Res<Sim>,
    player: Res<PlayerState>,
    cockpit: Res<Cockpit>,
    input: Res<FlightInput>,
    pilot: PilotStatus,
    ship: Query<(Entity, &Flight, &Combat), With<PlayerShip>>,
    hostiles: Query<&Brain, With<Hostile>>,
    allies: Query<&Brain, With<Ally>>,
    mut hud: Query<&mut Text, With<Hud>>,
    time: Res<Time>,
    mut notice: ResMut<Notice>,
) {
    notice.ttl = (notice.ttl - time.delta_secs()).max(0.0);
    let Ok(mut text) = hud.single_mut() else {
        return;
    };
    let world = sim.0.world();
    let Some(sys) = player.system else {
        *text = Text::new("IN TRANSIT...");
        return;
    };
    let reg = world.registry();
    let sd = reg.system(sys);
    let trader = world.traders().iter().find(|t| t.id == player.trader);
    let capital = trader.map(|t| t.capital).unwrap_or(0);
    let (cargo_used, cargo_cap) = trader
        .map(|t| {
            let used: u32 = t.cargo.iter().map(|(c, q)| q * reg.commodity(*c).unit_mass).sum();
            // Through `hold_capacity`, so a fitted cargo bay shows on the gauge as
            // well as in what the market will let you buy.
            (used, world.hold_capacity(t.id).unwrap_or(0))
        })
        .unwrap_or((0, 0));

    let body = if cockpit.docked && cockpit.screen == Screen::Outfitter {
        // The outfitter: the price ladder, gated on this station's tech level, and
        // the consumables docking no longer gives away (REVIEW.md 3.2).
        let mut s = format!(
            "OUTFITTER \u{2014} {}   tech level {}\nCapital {} cr     FUEL {:.1}/{:.1} LY     MISSILES {}/{}\n\n",
            sd.name, sd.tech_level, capital, pilot.fuel.0, MAX_FUEL, pilot.missiles.ammo, pilot.outfit.missile_capacity
        );
        let stock: Vec<_> = reg.equipment_for_tech(sd.tech_level).collect();
        if stock.is_empty() {
            s += "  This station stocks nothing. Try a more industrial world.\n";
        }
        for (i, (id, def)) in stock.iter().enumerate() {
            let fitted = trader.is_some_and(|t| t.has(*id));
            let cursor = if i == cockpit.outfit_cursor { '>' } else { ' ' };
            let mark = if fitted { "FITTED" } else { "      " };
            s += &format!(
                "{} {:<22} {:>6} cr  TL{:<2} {}  {}\n",
                cursor, def.name, def.price, def.tech_level, mark, def.description
            );
        }
        let (fuel_price, missile_price) = world
            .station_prices()
            .map_or(("free".to_string(), "free".to_string()), |st| {
                (format!("{}cr/0.1LY", st.fuel_price), format!("{}cr each", st.missile_price))
            });
        s += &format!(
            "\nFuel {fuel_price}   Missiles {missile_price}\n\nUp/Down select   B buy   V sell back   F fill tank   R rearm   O market   Space undock"
        );
        s
    } else if cockpit.docked {
        let market = &world.markets()[sys.index()];
        let mut s = format!("DOCKED \u{2014} {}\nCapital {} cr     trade qty {}\n\n", sd.name, capital, cockpit.qty);
        for (i, (c, good)) in market.goods.iter().enumerate() {
            let held = trader.and_then(|t| t.cargo.get(c)).copied().unwrap_or(0);
            let cursor = if i == cockpit.cursor { '>' } else { ' ' };
            // Flag contraband here, where the decision is actually made.
            let flag = if reg.commodity(*c).illegal { "ILLEGAL" } else { "" };
            s += &format!(
                "{} {:<10} price {:>5}   stock {:>5}   held {:>3}  {}\n",
                cursor,
                reg.commodity_name(*c),
                good.price,
                good.stock,
                held,
                flag
            );
        }
        s += "\nUp/Down select   [ / ] qty   B buy   S sell   O outfitter   Space undock";
        s
    } else {
        let range = ship
            .single()
            .map(|(_, f, _)| f.0.position.distance(STATION_POS))
            .unwrap_or(0.0);
        // The corridor is the trip; show how much of it is left.
        let range_txt = if range >= 1000.0 {
            format!("{:.1}k", range / 1000.0)
        } else {
            format!("{range:.0}")
        };
        let torus = if input.injectors {
            "INJECTORS"
        } else if input.torus {
            "ENGAGED"
        } else if input.mass_locked && pilot.outfit.injectors {
            "MASS-LOCKED  [I] injectors"
        } else if input.mass_locked {
            "MASS-LOCKED"
        } else {
            "ready"
        };
        let enemies = hostiles.iter().count();
        let navy = allies.iter().count();
        let me = ship.single().ok().map(|(e, ..)| e);
        let hunting = allies.iter().filter(|b| me.is_some_and(|me| b.0.attacking(me))).count();
        let friendlies =
            if hunting > 0 { format!("{navy} ({hunting} HUNTING YOU)") } else { navy.to_string() };
        let wkind = if WEAPONS[pilot.weapon.0].gimbal.is_some() {
            "gimbal"
        } else {
            "fixed"
        };
        // Speed/throttle/hull/shield and the locked-target readout are on the
        // graphical gauges now (see `update_gauges`); this panel is nav + status.
        let ecm_state = if !pilot.outfit.ecm {
            "not fitted"
        } else if pilot.ecm.cooldown > 0.0 {
            "charging"
        } else {
            "ready"
        };
        let missile_state = if pilot.outfit.missile_capacity == 0 {
            "no rack".to_string()
        } else {
            format!("{}/{}", pilot.missiles.ammo, pilot.outfit.missile_capacity)
        };
        let status = pilot.rap.status().label();
        // The ladder, and the next rung — a score you cannot see the next step of
        // is just a number.
        let rank = match pilot.rating.0.to_next() {
            Some(n) => format!("{}  ({} kills, {n} to next)", pilot.rating.0.title(), pilot.rating.0.kills),
            None => format!("{}  ({} kills)", pilot.rating.0.title(), pilot.rating.0.kills),
        };
        let bounty = if pilot.rap.bounty > 0 { format!("   bounty {}", pilot.rap.bounty) } else { String::new() };
        let mut s = format!(
            "SYSTEM  {}   danger {:.2}   tech {}   gov {}\nSTATION {} away     TORUS {}  [J]\nCapital {} cr     CARGO {}/{}     HOSTILES {}   NAVY {}\nSTATUS  {}{}\nRATING  {}\nWEAPON  {} ({})  [Tab switch]\nMISSILES {}  [M] fire     ECM {}  [E]\n",
            sd.name, sd.danger, sd.tech_level, sd.government, range_txt, torus,
            capital, cargo_used, cargo_cap, enemies, friendlies, status, bounty, rank,
            WEAPONS[pilot.weapon.0].name, wkind, missile_state, ecm_state
        );
        // Oolite's pirate bargain, spelled out while a pack is on you.
        let t = &pilot.tribute;
        if t.paid >= t.demand && t.paid > 0 && enemies > 0 {
            s += &format!("PIRATES SATISFIED ({} t jettisoned)\n", t.paid);
        } else if hostiles.iter().any(|b| me.is_some_and(|me| b.0.attacking(me))) {
            s += &format!("PIRATES DEMAND {} t CARGO   jettisoned {}   [D] dump\n", t.demand, t.paid);
        }
        // The scan, and the flavour line that makes a system a place rather than a
        // row of numbers (REVIEW.md 3.6).
        if pilot.scan.progress > 0.0 {
            s += &format!("\n*** POLICE SCAN {:.0}% ***\n", (pilot.scan.progress / SCAN_TIME * 100.0).min(99.0));
        } else if pilot.scan.message > 0.0 {
            s += if pilot.scan.found {
                "\n*** CONTRABAND SEIZED \u{2014} YOU ARE WANTED ***\n"
            } else {
                "\nSCAN CLEAR.\n"
            };
        }
        if !sd.description.is_empty() {
            s += &format!("\n{}\n", sd.description);
        }
        s += &format!("\nJump to (fuel {:.1}/{:.1}):\n", pilot.fuel.0, MAX_FUEL);
        for (i, &dest) in sd.connections.iter().enumerate().take(9) {
            let dist = nav::jump_distance(sd.position, reg.system(dest).position);
            let cost = nav::jump_fuel_cost(dist);
            let short = if nav::can_jump(pilot.fuel.0, dist) { "" } else { "   -- not enough fuel" };
            s += &format!("  [{}] {}  {cost:.1}{short}\n", i + 1, reg.system(dest).name);
        }
        // Talk the pilot into the slot. Docking is a skill test now (REVIEW.md
        // 3.4), so the HUD names the one thing that is wrong rather than leaving
        // them to guess why `Space` does nothing.
        s += &match pilot.approach.verdict {
            Some(docking::Verdict::Cleared) => {
                "\n[Space] DOCK \u{2014} CLEARED".to_string()
            }
            Some(docking::Verdict::Refused(fault)) if pilot.outfit.docking_computer => {
                format!("\nAPPROACH: {}      [Space] docking computer", fault.hint())
            }
            Some(docking::Verdict::Refused(fault)) => {
                format!("\nAPPROACH: {}", fault.hint())
            }
            _ if pilot.outfit.docking_computer && range < AUTODOCK_RANGE => {
                "\n[Space] docking computer".to_string()
            }
            _ => String::new(),
        };
        s += "\nW/S throttle  J torus  I injectors  arrows roll/pitch  , . yaw  T lock  A fire  M msl  E ecm   (1-9 jump)";
        s
    };
    let body = if notice.ttl > 0.0 { format!("{}\n\n{body}", notice.text) } else { body };
    *text = Text::new(body);
}

/// The energy gauge.
///
/// Its own system rather than another slot in `update_gauges`' `ParamSet`, which
/// is already at Bevy's eight-query limit.
fn update_energy_gauge(
    energy: Res<Energy>,
    mut fill: Query<(&mut Node, &mut BackgroundColor), With<EnergyFill>>,
) {
    if let Ok((mut n, mut bg)) = fill.single_mut() {
        let frac = energy.0.frac();
        n.width = Val::Percent(frac.clamp(0.0, 1.0) * 100.0);
        // Red when the bank is too low to keep the shields up *and* shoot — the
        // moment the pilot has to choose.
        *bg = BackgroundColor(if frac < 0.2 {
            Color::srgb(1.0, 0.3, 0.25)
        } else if frac < 0.5 {
            Color::srgb(1.0, 0.85, 0.35)
        } else {
            Color::srgb(0.55, 1.0, 0.6)
        });
    }
}

/// Reposition the scanner blips each frame: project every contact into the
/// player's local frame ([`radar_contact`]) and place it on the disc. `+Y` on the
/// disc is dead ahead (top of the scanner); UI `top` grows downward, so the disc
/// `y` is inverted. Contacts behind the ship are dimmed.
#[allow(clippy::type_complexity)]
fn update_radar(
    pstate: Res<PlayerState>,
    cockpit: Res<Cockpit>,
    player_q: Query<(Entity, &Transform), With<PlayerShip>>,
    hostiles: Query<&Transform, (With<Hostile>, Without<PlayerShip>)>,
    allies: Query<(&Transform, &Brain), (With<Ally>, Without<PlayerShip>, Without<Hostile>)>,
    civilians: Query<&Transform, (With<Civilian>, Without<PlayerShip>)>,
    mut blips: Query<(&mut Node, &mut Visibility, &mut BackgroundColor), With<RadarBlip>>,
) {
    let Ok((me, ptf)) = player_q.single() else {
        for (_, mut v, _) in &mut blips {
            *v = Visibility::Hidden;
        }
        return;
    };

    // Contacts: hostiles (red), allies (teal, or red while hunting the player),
    // civilians (yellow), and the station (green), while flying.
    let red = Color::srgb(1.0, 0.3, 0.3);
    let mut contacts: Vec<(Vec3, Color)> = Vec::new();
    if !(cockpit.docked || pstate.system.is_none()) {
        for tf in &hostiles {
            contacts.push((tf.translation, red));
        }
        for (tf, brain) in &allies {
            let color = if brain.0.attacking(me) { red } else { Color::srgb(0.3, 0.9, 1.0) };
            contacts.push((tf.translation, color));
        }
        for tf in &civilians {
            contacts.push((tf.translation, Color::srgb(1.0, 0.9, 0.3)));
        }
        contacts.push((STATION_POS, Color::srgb(0.4, 1.0, 0.6)));
    }

    let mut it = contacts.into_iter();
    for (mut node, mut vis, mut bg) in &mut blips {
        match it.next() {
            Some((pos, color)) => {
                let rc = radar_contact(ptf.translation, ptf.rotation, pos);
                let d = rc.disc(RADAR_RANGE);
                node.left = Val::Px(RADAR_RADIUS_PX + d.x * RADAR_RADIUS_PX - RADAR_BLIP_PX * 0.5);
                node.top = Val::Px(RADAR_RADIUS_PX - d.y * RADAR_RADIUS_PX - RADAR_BLIP_PX * 0.5);
                *bg = BackgroundColor(if rc.ahead { color } else { color.with_alpha(0.45) });
                *vis = Visibility::Visible;
            }
            None => *vis = Visibility::Hidden,
        }
    }
}

/// Drive the instrument gauges from live state: fill widths for speed, throttle,
/// hull and shield (with warning colours), plus the locked-target panel and its
/// own hull/shield bars. A `ParamSet` holds the several `&mut Node` fill queries so
/// they never alias.
#[allow(clippy::type_complexity)]
#[allow(clippy::too_many_arguments)]
fn update_gauges(
    throttle: Res<Throttle>,
    lock: Res<LockInfo>,
    weapon: Res<PlayerWeapon>,
    fuel: Res<Fuel>,
    heat: Res<LaserHeat>,
    player: Query<(&Flight, &Combat), With<PlayerShip>>,
    mut fills: ParamSet<(
        Query<&mut Node, With<SpeedFill>>,
        Query<(&mut Node, &mut BackgroundColor), With<ThrottleFill>>,
        Query<(&mut Node, &mut BackgroundColor), With<HullFill>>,
        Query<&mut Node, With<ShieldFill>>,
        Query<&mut Node, With<TargetHullFill>>,
        Query<&mut Node, With<TargetShieldFill>>,
        Query<&mut Node, With<FuelFill>>,
        Query<(&mut Node, &mut BackgroundColor), With<TempFill>>,
    )>,
    mut panel: Query<&mut Visibility, With<TargetPanel>>,
    mut ttext: Query<&mut Text, With<TargetText>>,
) {
    fn set_w(node: &mut Node, frac: f32) {
        node.width = Val::Percent(frac.clamp(0.0, 1.0) * 100.0);
    }

    // Against the ship's *own* top speed, now that hulls differ (REVIEW.md 3.11):
    // a full bar means "flat out in this ship", which is what a pilot needs.
    let (speed_frac, hull_frac, shield_frac) = player
        .single()
        .map(|(f, c)| {
            (
                f.0.speed() / f.0.handling.max_speed.max(1.0),
                c.0.hull_frac(),
                c.0.shield_frac(),
            )
        })
        .unwrap_or((0.0, 0.0, 0.0));

    if let Ok(mut n) = fills.p0().single_mut() {
        set_w(&mut n, speed_frac);
    }
    if let Ok((mut n, mut bg)) = fills.p1().single_mut() {
        set_w(&mut n, throttle.0.level);
        *bg = BackgroundColor(Color::srgb(0.4, 0.8, 1.0));
    }
    if let Ok((mut n, mut bg)) = fills.p2().single_mut() {
        set_w(&mut n, hull_frac);
        *bg = BackgroundColor(if hull_frac < 0.3 {
            Color::srgb(1.0, 0.3, 0.2)
        } else {
            Color::srgb(1.0, 0.7, 0.3)
        });
    }
    if let Ok(mut n) = fills.p3().single_mut() {
        set_w(&mut n, shield_frac);
    }
    if let Ok(mut n) = fills.p6().single_mut() {
        set_w(&mut n, fuel.0 / MAX_FUEL);
    }
    if let Ok((mut n, mut bg)) = fills.p7().single_mut() {
        set_w(&mut n, heat.0.frac());
        // Cool = blue, hot = amber, cut out = red.
        *bg = BackgroundColor(if heat.0.is_cut_out() {
            Color::srgb(1.0, 0.25, 0.2)
        } else if heat.0.frac() > 0.7 {
            Color::srgb(1.0, 0.6, 0.2)
        } else {
            Color::srgb(0.5, 0.85, 1.0)
        });
    }
    // Locked-target panel: toggle, fill its bars, and write its readout + cue.
    if let Ok(mut v) = panel.single_mut() {
        *v = if lock.locked { Visibility::Visible } else { Visibility::Hidden };
    }
    if lock.locked {
        if let Ok(mut n) = fills.p4().single_mut() {
            set_w(&mut n, lock.hull_frac);
        }
        if let Ok(mut n) = fills.p5().single_mut() {
            set_w(&mut n, lock.shield_frac);
        }
        if let Ok(mut t) = ttext.single_mut() {
            let closing = if lock.closing >= 0.0 { "closing" } else { "opening" };
            let cue = if !lock.in_range {
                "OUT OF RANGE"
            } else if WEAPONS[weapon.0].gimbal.is_some() {
                if lock.gimbal_locked { "GIMBAL LOCKED \u{2014} FIRE" } else { "out of gimbal arc" }
            } else if lock.on_target {
                "ON TARGET \u{2014} FIRE"
            } else {
                "fly nose onto the target"
            };
            *t = Text::new(format!(
                "TARGET\nrange {:>5.0}   {} {:>3.0}\n{}",
                lock.range,
                closing,
                lock.closing.abs(),
                cue
            ));
        }
    }
}

/// Drive the roll and pitch indicator knobs from the live attitude input, and the
/// compass blip from the station's direction in the ship's local frame (a blip
/// pushed to the rim and dimmed when the station is behind you).
#[allow(clippy::type_complexity)]
fn update_indicators(
    input: Res<FlightInput>,
    player: Query<&Transform, With<PlayerShip>>,
    mut set: ParamSet<(
        Query<&mut Node, With<RollKnob>>,
        Query<&mut Node, With<PitchKnob>>,
        Query<(&mut Node, &mut BackgroundColor), With<CompassDot>>,
    )>,
) {
    if let Ok(mut n) = set.p0().single_mut() {
        n.left = Val::Percent(50.0 + input.roll.clamp(-1.0, 1.0) * 45.0);
    }
    if let Ok(mut n) = set.p1().single_mut() {
        n.left = Val::Percent(50.0 + input.pitch.clamp(-1.0, 1.0) * 45.0);
    }

    if let Ok(ptf) = player.single() {
        // Station direction in the ship's local frame (-Z forward, +X right, +Y up).
        let d = (ptf.rotation.inverse() * (STATION_POS - ptf.translation)).normalize_or_zero();
        let ahead = d.z < 0.0;
        let planar = Vec2::new(d.x, d.y);
        let plen = planar.length();
        // Ahead: offset by how far off-axis it is; behind: pin to the rim.
        let off = if plen < 1e-4 {
            Vec2::ZERO
        } else {
            (planar / plen) * if ahead { plen } else { 1.0 }
        };
        const CR: f32 = 30.0; // compass inner radius (px)
        const DOT: f32 = 6.0;
        if let Ok((mut n, mut bg)) = set.p2().single_mut() {
            n.left = Val::Px(CR + off.x * CR - DOT / 2.0);
            n.top = Val::Px(CR - off.y * CR - DOT / 2.0); // UI top grows downward
            *bg = BackgroundColor(if ahead {
                Color::srgb(0.4, 1.0, 0.6)
            } else {
                Color::srgba(0.4, 1.0, 0.6, 0.4)
            });
        }
    }
}

/// Build a flat-shaded mesh from convex faces given as vertex-index loops. Each
/// face gets a single outward normal (from its centroid), and its winding is fixed
/// to face outward — so faceted, low-poly shapes (the Oolite look) render cleanly
/// without authoring per-vertex normals or worrying about winding order.
fn faceted_mesh(verts: &[Vec3], faces: &[&[usize]]) -> Mesh {
    let mut positions: Vec<[f32; 3]> = Vec::new();
    let mut normals: Vec<[f32; 3]> = Vec::new();
    let mut indices: Vec<u32> = Vec::new();
    for face in faces {
        let centroid = face.iter().map(|&i| verts[i]).sum::<Vec3>() / face.len() as f32;
        let outward = centroid.normalize_or_zero();
        let base = positions.len() as u32;
        for &i in *face {
            positions.push(verts[i].to_array());
            normals.push(outward.to_array());
        }
        // Fan-triangulate, flipping any triangle that would wind inward.
        for k in 1..face.len() as u32 - 1 {
            let p0 = verts[face[0]];
            let p1 = verts[face[k as usize]];
            let p2 = verts[face[(k + 1) as usize]];
            if (p1 - p0).cross(p2 - p0).dot(outward) >= 0.0 {
                indices.extend([base, base + k, base + k + 1]);
            } else {
                indices.extend([base, base + k + 1, base + k]);
            }
        }
    }
    Mesh::new(PrimitiveTopology::TriangleList, RenderAssetUsages::default())
        .with_inserted_attribute(Mesh::ATTRIBUTE_POSITION, positions)
        .with_inserted_attribute(Mesh::ATTRIBUTE_NORMAL, normals)
        .with_inserted_indices(Indices::U32(indices))
}

/// The Coriolis station: a unit **cuboctahedron** (six square + eight triangular
/// faces), Oolite's iconic "hexagonal" starport. Scaled up and given a docking
/// slot separately; slowly rotates about the docking axis.
fn coriolis_mesh() -> Mesh {
    let v = [
        Vec3::new(1., 1., 0.),
        Vec3::new(1., -1., 0.),
        Vec3::new(-1., 1., 0.),
        Vec3::new(-1., -1., 0.),
        Vec3::new(1., 0., 1.),
        Vec3::new(1., 0., -1.),
        Vec3::new(-1., 0., 1.),
        Vec3::new(-1., 0., -1.),
        Vec3::new(0., 1., 1.),
        Vec3::new(0., 1., -1.),
        Vec3::new(0., -1., 1.),
        Vec3::new(0., -1., -1.),
    ];
    let faces: &[&[usize]] = &[
        // Six square faces (aligned with the cube faces).
        &[0, 4, 1, 5],
        &[2, 6, 3, 7],
        &[0, 8, 2, 9],
        &[1, 10, 3, 11],
        &[4, 8, 6, 10],
        &[5, 9, 7, 11],
        // Eight triangular faces (aligned with the cube corners).
        &[0, 8, 4],
        &[0, 9, 5],
        &[1, 4, 10],
        &[1, 11, 5],
        &[2, 6, 8],
        &[2, 9, 7],
        &[3, 10, 6],
        &[3, 7, 11],
    ];
    faceted_mesh(&v, faces)
}

// --- The Oolite ship roster (procedural faceted hulls) -----------------------
//
// Recognisable low-poly stand-ins for Oolite's main ships, built from the
// `faceted_mesh` primitives rather than the game's `.dat` models (which are not
// redistributable and this build loads no external assets). Proportions follow
// each ship's silhouette so roles read at a glance: sleek darts for fighters,
// wide flat deltas for light craft, bulky hex hulls for traders. They are
// coloured by faction at spawn.

/// A six-vertex faceted **dart** hull: pointed nose at `-Z`, tail at `+Z`, with
/// the given half-width and dorsal/ventral heights. The convex form keeps
/// `faceted_mesh`'s centroid normals correct; proportions distinguish the ships.
fn dart_hull(nose: f32, tail: f32, half_w: f32, top: f32, bot: f32, mid: f32) -> Mesh {
    let v = [
        Vec3::new(0., 0., -nose),
        Vec3::new(0., 0., tail),
        Vec3::new(half_w, 0., mid),
        Vec3::new(-half_w, 0., mid),
        Vec3::new(0., top, mid),
        Vec3::new(0., -bot, mid),
    ];
    let faces: &[&[usize]] = &[
        &[0, 2, 4], &[0, 4, 3], &[0, 3, 5], &[0, 5, 2],
        &[1, 4, 2], &[1, 3, 4], &[1, 5, 3], &[1, 2, 5],
    ];
    faceted_mesh(&v, faces)
}

/// A bulky freighter hull: a hexagonal (elliptical) cross-section tapering to a
/// nose and tail — the trader silhouette (Python, Boa, Anaconda-alikes).
fn freighter_hull(nose: f32, tail: f32, radius: f32, height: f32) -> Mesh {
    const SIDES: usize = 6;
    let mut v = vec![Vec3::new(0., 0., -nose), Vec3::new(0., 0., tail)];
    for i in 0..SIDES {
        let a = i as f32 / SIDES as f32 * TAU;
        v.push(Vec3::new(a.cos() * radius, a.sin() * height, 0.2));
    }
    let mut faces: Vec<[usize; 3]> = Vec::new();
    for i in 0..SIDES {
        let a = 2 + i;
        let b = 2 + (i + 1) % SIDES;
        faces.push([0, a, b]); // nose fan
        faces.push([1, b, a]); // tail fan
    }
    let refs: Vec<&[usize]> = faces.iter().map(|f| f.as_slice()).collect();
    faceted_mesh(&v, &refs)
}

/// Build a hull mesh from a data-driven [`ShipVisual`]: the silhouette family
/// selects the primitive, and the dimensions set its proportions. Adding a ship to
/// a mod (with a `visual` block) gives it a hull with no client code change.
fn build_hull(v: &ShipVisual) -> Mesh {
    let tail = v.length * tail_fraction(v.hull);
    match v.hull {
        HullShape::Dart => dart_hull(
            v.length - tail,
            tail,
            v.width,
            v.height,
            v.height * 0.72,
            v.length * 0.1,
        ),
        HullShape::Freighter => freighter_hull(v.length - tail, tail, v.width, v.height),
    }
}

/// How much of a hull's length lies aft of its origin. A dart's longer nose
/// gives it a forward rake.
fn tail_fraction(hull: HullShape) -> f32 {
    match hull {
        HullShape::Dart => 0.4,
        HullShape::Freighter => 0.5,
    }
}

/// Where a ship's engine glow sits and its size, as a transform of a unit
/// sphere: a flat disc on the hull's tail point, sized from the hull's
/// cross-section (`width` is a half-span, `height` the rise above the keel).
fn engine_glow(v: Option<&ShipVisual>) -> Transform {
    let (tail, half_w, h) = match v {
        Some(v) => (v.length * tail_fraction(v.hull), v.width, v.height),
        // The fallback dart's dimensions.
        None => (43.0, 31.0, 12.0),
    };
    Transform::from_xyz(0.0, 0.0, tail).with_scale(Vec3::new(0.4 * half_w, 0.5 * h, ENGINE_GLOW_DEPTH))
}

/// One glow per nozzle of a hull model.
fn nozzle_glows(m: &HullModel) -> Vec<Transform> {
    m.engines
        .iter()
        .map(|e| {
            Transform::from_translation(Vec3::from_array(e.at))
                .with_scale(Vec3::new(e.size[0], e.size[1], ENGINE_GLOW_DEPTH))
        })
        .collect()
}

/// Build a flat-shaded mesh from a hull model: every triangle is lit by its own
/// normal, so facets read crisply. Faces are wound outward (checked at link).
fn model_mesh(m: &HullModel) -> Mesh {
    let mut positions: Vec<[f32; 3]> = Vec::new();
    let mut normals: Vec<[f32; 3]> = Vec::new();
    for face in &m.faces {
        let p = |k: usize| Vec3::from_array(m.vertices[face[k] as usize]);
        for k in 1..face.len() - 1 {
            let (a, b, c) = (p(0), p(k), p(k + 1));
            let n = (b - a).cross(c - a).normalize_or_zero().to_array();
            positions.extend([a.to_array(), b.to_array(), c.to_array()]);
            normals.extend([n, n, n]);
        }
    }
    Mesh::new(PrimitiveTopology::TriangleList, RenderAssetUsages::default())
        .with_inserted_attribute(Mesh::ATTRIBUTE_POSITION, positions)
        .with_inserted_attribute(Mesh::ATTRIBUTE_NORMAL, normals)
}

/// The player's engine glow; holds the scale it has at full speed.
#[derive(Component)]
struct EngineGlow(Vec3);

/// Engine-glow depth (a radius, m) at full speed.
const ENGINE_GLOW_DEPTH: f32 = 2.0;
const PLAYER_ENGINE_EMISSIVE: LinearRgba = LinearRgba::rgb(4.0, 1.6, 0.3);

/// Size and brighten the player's engine glow with speed, flaring it past
/// full on the torus drive or injectors, so speed shows without the gauge.
fn engine_throttle(
    input: Res<FlightInput>,
    player: Query<&Flight, With<PlayerShip>>,
    mut glow: Query<(&EngineGlow, &mut Transform, &MeshMaterial3d<StandardMaterial>), Without<PlayerShip>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
) {
    let Ok(flight) = player.single() else { return };
    let drive = if input.torus || input.injectors {
        1.6
    } else {
        flight.0.speed / flight.0.handling.max_speed.max(1.0)
    };
    for (full, mut tf, material) in &mut glow {
        let girth = 0.5 + 0.5 * drive;
        tf.scale = full.0 * Vec3::new(girth, girth, 1.0 + 4.0 * drive);
        if let Some(m) = materials.get_mut(&material.0) {
            m.emissive = PLAYER_ENGINE_EMISSIVE * (0.25 + 0.75 * drive);
        }
    }
}

/// The data-driven ship visuals: a mesh + tinted material per [`ShipId`], built
/// once from the registry's `ShipDef.visual` blocks, plus a generic fallback for
/// any ship that declares none. Every agent renders as its *own* ship type, so the
/// variety is authored in content, not hard-coded here.
#[derive(Resource)]
struct ShipVisuals {
    by_ship: HashMap<ShipId, (Handle<Mesh>, Handle<StandardMaterial>)>,
    fallback: (Handle<Mesh>, Handle<StandardMaterial>),
    /// Engine-glow placements per ship type, one per nozzle.
    glows: HashMap<ShipId, Vec<Transform>>,
    /// Shared engine-glow mesh (a unit sphere) + material.
    engine_mesh: Handle<Mesh>,
    engine_mat: Handle<StandardMaterial>,
}

impl ShipVisuals {
    fn get(&self, ship: ShipId) -> (Handle<Mesh>, Handle<StandardMaterial>) {
        self.by_ship.get(&ship).cloned().unwrap_or_else(|| self.fallback.clone())
    }

    fn glow(&self, ship: ShipId) -> Vec<Transform> {
        self.glows.get(&ship).cloned().unwrap_or_else(|| vec![engine_glow(None)])
    }

    /// Attach a ship's hull mesh and a tail engine-glow as children of `parent`
    /// (which must carry the gameplay components, `Transform`, and `Visibility`).
    fn attach(&self, commands: &mut Commands, parent: Entity, ship: ShipId) {
        let (mesh, material) = self.get(ship);
        commands.spawn((Mesh3d(mesh), MeshMaterial3d(material), Transform::default(), ChildOf(parent)));
        for glow in self.glow(ship) {
            commands.spawn((
                Mesh3d(self.engine_mesh.clone()),
                MeshMaterial3d(self.engine_mat.clone()),
                glow,
                ChildOf(parent),
            ));
        }
    }
}

/// Spawn one labelled HUD bar — a `label` plus a track holding a coloured fill —
/// as a child of `panel`. The fill carries `marker`; [`update_gauges`] drives its
/// width each frame. Kept generic so every gauge is one call.
fn spawn_bar<M: Component>(commands: &mut Commands, panel: Entity, label: &str, color: Color, marker: M) {
    let row = commands
        .spawn((
            Node {
                width: Val::Percent(100.0),
                height: Val::Px(11.0),
                align_items: AlignItems::Center,
                column_gap: Val::Px(6.0),
                ..default()
            },
            ChildOf(panel),
        ))
        .id();
    commands.spawn((
        Text::new(label),
        TextFont { font_size: 10.0, ..default() },
        TextColor(Color::srgb(0.6, 0.75, 0.85)),
        Node { width: Val::Px(34.0), ..default() },
        ChildOf(row),
    ));
    let track = commands
        .spawn((
            Node { flex_grow: 1.0, height: Val::Px(7.0), ..default() },
            BackgroundColor(Color::srgba(1.0, 1.0, 1.0, 0.08)),
            ChildOf(row),
        ))
        .id();
    commands.spawn((
        Node { width: Val::Percent(50.0), height: Val::Percent(100.0), ..default() },
        BackgroundColor(color),
        marker,
        ChildOf(track),
    ));
}

/// Spawn a centre-zero indicator bar (a track with a centre tick and a sliding
/// knob carrying `marker`) as a child of `panel` — used for the roll and pitch
/// indicators, whose knob [`update_indicators`] slides with the attitude input.
fn spawn_indicator<M: Component>(commands: &mut Commands, panel: Entity, label: &str, marker: M) {
    let row = commands
        .spawn((
            Node {
                width: Val::Percent(100.0),
                height: Val::Px(11.0),
                align_items: AlignItems::Center,
                column_gap: Val::Px(6.0),
                ..default()
            },
            ChildOf(panel),
        ))
        .id();
    commands.spawn((
        Text::new(label),
        TextFont { font_size: 10.0, ..default() },
        TextColor(Color::srgb(0.6, 0.75, 0.85)),
        Node { width: Val::Px(34.0), ..default() },
        ChildOf(row),
    ));
    let track = commands
        .spawn((
            Node { flex_grow: 1.0, height: Val::Px(7.0), ..default() },
            BackgroundColor(Color::srgba(1.0, 1.0, 1.0, 0.08)),
            ChildOf(row),
        ))
        .id();
    // Centre reference tick.
    commands.spawn((
        Node {
            position_type: PositionType::Absolute,
            left: Val::Percent(50.0),
            width: Val::Px(1.0),
            height: Val::Percent(100.0),
            ..default()
        },
        BackgroundColor(Color::srgba(0.6, 0.8, 1.0, 0.4)),
        ChildOf(track),
    ));
    // Sliding knob (centred at rest; `margin.left = -2` centres its 4px width).
    commands.spawn((
        Node {
            position_type: PositionType::Absolute,
            left: Val::Percent(50.0),
            width: Val::Px(4.0),
            height: Val::Percent(100.0),
            margin: UiRect { left: Val::Px(-2.0), ..default() },
            ..default()
        },
        BackgroundColor(Color::srgb(0.7, 0.95, 1.0)),
        marker,
        ChildOf(track),
    ));
}

/// Deterministic near-uniform points on the unit sphere (golden-angle spiral) for
/// the starfield — no RNG, so the sky is identical every run.
fn fibonacci_sphere(n: usize) -> Vec<Vec3> {
    let golden = PI * (3.0 - 5.0_f32.sqrt());
    (0..n)
        .map(|i| {
            let y = 1.0 - (i as f32 / (n as f32 - 1.0)) * 2.0;
            let r = (1.0 - y * y).max(0.0).sqrt();
            let t = golden * i as f32;
            Vec3::new(t.cos() * r, y, t.sin() * r)
        })
        .collect()
}

/// A cheap integer hash to a float in `[0, 1)`. Not an RNG — it holds no state, so
/// the same input always yields the same output — which lets the starfield look
/// randomly scattered while staying byte-identical every run.
fn hash01(mut x: u32) -> f32 {
    x ^= x >> 16;
    x = x.wrapping_mul(0x7feb_352d);
    x ^= x >> 15;
    x = x.wrapping_mul(0x846c_a68b);
    x ^= x >> 16;
    x as f32 / u32::MAX as f32
}

/// A naturally-scattered starfield: `n` points placed by **uniform random**
/// sampling of the sphere (from a hash of the index), so the sky looks randomly
/// strewn rather than the ordered spiral a Fibonacci lattice produces — while
/// remaining deterministic (no RNG). `z = 1 - 2u`, `phi = 2*pi*v` is the standard
/// area-uniform sphere sampling.
fn starfield(n: usize) -> Vec<Vec3> {
    (0..n as u32)
        .map(|i| {
            let u = hash01(i.wrapping_mul(2).wrapping_add(0x9e37_79b9));
            let v = hash01(i.wrapping_mul(2).wrapping_add(0x85eb_ca6b));
            let z = 1.0 - 2.0 * u;
            let r = (1.0 - z * z).max(0.0).sqrt();
            let phi = TAU * v;
            Vec3::new(r * phi.cos(), z, r * phi.sin())
        })
        .collect()
}
