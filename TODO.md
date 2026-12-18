# TODO

Outstanding work for Drift. For rationale and sequencing see [docs/dev/roadmap.md](docs/dev/roadmap.md); for the multiplayer plan see [docs/dev/multiplayer.md](docs/dev/multiplayer.md). For what is already built, see [CHANGELOG.md](CHANGELOG.md).

## Critical

## High

### Near-term (highest leverage)

- [ ] **Playtest all of it on a display.** The game now *launches and renders* (RTX 4060, Vulkan) and the HUD reads correctly — system/danger/tech/gov, the flavour line, `RATING HARMLESS (0 kills, 4 to next)`, `MISSILES no rack`, `ECM not fitted`, and the new `ENRG` gauge. But nobody has *flown* it: no constant below has been checked against how it feels. In rough order of how likely it is to be wrong:

      - [ ] **The corridor.** `STATION_DISTANCE`, `MASS_LOCK_RANGE`, `ENGAGE_RANGE`, `corridor_pos`'s spread. Tune `STATION_DISTANCE` first — all of the arrival pacing follows from it.

      - [ ] **Docking tolerances.** `docking::SLOT_RADIUS`, `APPROACH_COS`, `ROLL_COS`, `SPEED_LIMIT`, and `COLLISION_DAMAGE_PER_SPEED`. A skill test that is merely annoying is worse than none, and this is the one that decides whether the docking computer feels like a relief or a cheat.

      - [ ] **The energy bank.** `energy::RECHARGE_FRACTION`, `SHIELD_ENERGY_PER_POINT`, and each weapon's `energy`. The intended feel is "I cannot both shoot and keep my shields up"; if the bank never empties there is no decision, and if it always is, no combat.

      - [ ] **Ship stats now that they are data-driven.** A Navy Frigate went from a hardcoded 55 hull to 240, and a Pirate Raider from 40 to 72. That is what `mods/core/ships/ships.ron` always said they were, but nobody has fought one.

      - [ ] **The equipment ladder's prices** against how fast credits actually accumulate, and the **combat rating** thresholds (`rating::LADDER`) against how fast kills do.

      - [ ] **Scan frequency** (`SCAN_RANGE`, `SCAN_TIME`, `SCAN_MIN_GOVERNMENT`) — smuggling should be a gamble, not a toll.

      - [ ] **The chase camera and ship scale.** First look at a rendered frame: the player's hull fills a large part of the view and reads flat from directly behind. Pre-existing, but now visible.

- [ ] **Sell contraband at a premium where it is illegal.** The goods, the scans and the seizure all exist, but the *reason* to carry them is thin while pricing is blind to legality: a smuggler's margin should come from the risk. Wants a pricing term (or a scripted strategy — the layer is already there) that marks illegal goods up in high-government systems.

- [ ] **Ship this generator at the game.** `drift-cli generate` produces a validated galaxy of any size, but `mods/core` still ships the eight hand-authored systems and the flight client still starts at `core:lave`. Decide whether a generated galaxy is the default, a `--galaxy` option, or a separate mod, and give the client a start system that does not assume Lave.

- [ ] **Sun-skimming and the fuel scoop.** The one item on Elite's ladder with no counterpart here, deliberately left out rather than sold as a no-op.

- [ ] **A shipyard.** Equipment is a ratchet; hulls are not yet. `ShipDef` already carries everything a hull needs and the flight layer now reads all of it, so this is a `Command::BuyShip` and an outfitter screen.

- [ ] Verify `drift-client` (the egui observer) renders on a real display — it is compile-checked and unit-tested only.

## Medium

### Graphical client polish

- [ ] Pan/zoom the galaxy map.

### 3-D flight/combat (Bevy) — see [docs/dev/flight-combat.md](docs/dev/flight-combat.md)

- [ ] M1 — 3-D combat spectator (`drift-flight`). Renders the galaxy in 3-D and animates running battles from `EncounterView`; a pure read of the sim (no piloting, determinism firewall intact). The engine-agnostic `scene` model (sim -> 3-D geometry) is the tested core; the Bevy app is behind a `gui` feature so the default workspace build stays fast and Bevy-free. #in-progress

      - [ ] Animate agents (traders/pirates/navy) along jump edges, not just battles.

      - [ ] Orbit/pan/zoom camera; HUD; ship visuals as data.

- [ ] M2 — single-player in-system real-time flight, wired to the sim. Arcade flight (tested `flight` model) with a chase camera; the player is a real trader spawned through the command pipeline; the current system is populated with the agents the sim reports docked there; jumping (`1-9`) and cockpit trading/docking (fly to the station, `Space` to dock, market panel issuing `Buy`/`Sell`) all go through the pipeline. Determinism firewall intact (free-flight position never enters the sim). #in-progress

      - [x] Polish: HDR camera + bloom, engine glow, per-system star/planet flavour, spinning bodies, a jump flash.

      - [~] Cinematic jump transition; data-driven ship visuals (visuals **done** — `ShipDef.visual`; cinematic jump still open).

      - [x] **The inbound corridor** — Elite's *journey* (REVIEW.md scoreboard row 4, the one mechanism scored **Present**). The station sits `STATION_DISTANCE` (12 km at the time; 300 km since the move to metres, about 27 s on torus and 14 min on engines) down a lane from the witchpoint you arrive at, rather than 70 units away: ~20 s on the torus drive, ~90 s on engines. Mass-lock became **proximity**-based (`MASS_LOCK_RANGE`, set equal to `RADAR_RANGE`, and triggered by the station as well as by hostiles) instead of "any hostile anywhere in the system", which would have forbidden the drive outright over a lane this long. The torus drive is now **free** — it was burning 0.6 fuel/s from a 7.0 tank, conflating Oolite's torus drive with its fuel injectors; injectors return as equipment. Agents are strung along the lane (`corridor_pos`) and hold station beyond `ENGAGE_RANGE`, so the crossing is a gauntlet met one contact at a time. Camera far plane, planet, star and starfield rescaled for the new volume (the starfield previously sat *inside* the play area). This activates the scanner, compass, torus drive and mass-lock, all of which had nothing to do in the old two-second arena.

- [ ] M3 — single-player real-time combat. Pirates in the current system spawn as live hostiles that steer toward the player and fire; the player fires bolts (`A`); a tested `combat::Health` model (shield-then-hull) resolves hits; destroyed hostiles are removed and the player respawns on death. Client-side and authoritative for the player's fight. #in-progress

      - [x] Report outcomes to the sim: `DestroyedPirate` (removes the pirate, pays the bounty, credits bounty contracts) and `TraderDestroyed` (destroys the trader, pays insurance) commands, applied at the tick boundary — the flight layer stays authoritative for the player's fight but the sim records the consequences. Headless tests cover both.

      - [x] Explosions: a growing emissive flash plus a deterministic burst of fragments when any ship dies (player or hostile).

      - [x] Weapon variety: three selectable player weapons (fast Pulse, heavy Cannon, three-bolt Scatter), cycled with `Tab`, each with its own damage/fire-rate/bolt visuals; shown on the HUD.

      - [x] Elite-style targeting & flight feel. New tested, engine-agnostic `targeting` module: projectile **lead/intercept** solver, **radar contact** projection, and target-cycling helpers (19 unit tests). Wired into the Bevy app: `T` locks/cycles the nearest hostile with a reticle and a **lead pip** (fly the nose onto the pip to hit a moving target), a bottom-left **contact scanner** (bearing/range/elevation blips), **set-and-hold throttle** (`W`/`S`/`X`) instead of momentary thrust, a target data panel (range/closing/hull/shield + on-target cue), and hostiles that **lead their shots** and orbit rather than firing at where you were. **Gimballed vs fixed weapons**: the Pulse auto-tracks a locked target within a cone (`targeting::gimbal_aim`), the Cannon and Scatter fire straight. Math is verified headlessly; the Bevy rendering is compile-checked (needs a display for visual tuning).

      - [~] Escorts/navy fight alongside; ship-visual variety.

            - [x] Navy fights alongside: navy patrols the sim reports in the current system spawn as live **allies** that hunt the nearest hostile, lead their shots (shared `firing_solution`), and orbit — the mirror of the hostile AI, firing friendly bolts. Hostiles now target the nearest of the player *or* an ally, so it is a real skirmish; ally losses are local-only (the sim owns navy attrition, firewall intact). Allies show on the HUD (`NAVY n`) and scanner (teal). Wiring compile/clippy-checked; the shared combat math is unit-tested.

            - [ ] Player-hired escorts as entities; ship-visual variety.

      - [x] Oolite-aligned controls, HUD, and 3-D objects (from the OoliteProject source). Controls: roll ←/→, pitch ↑/↓, yaw `,`/`.`, throttle W/S, fire A, target T. Objects (procedural, no external assets): a rotating Coriolis cuboctahedron station with a docking slot; procedural faceted hulls built from two silhouette families (`HullShape::Dart` and `HullShape::Freighter`) via `faceted_mesh`/`dart_hull`/`freighter_hull`, assigned per ship by role (player Cobra, navy frigates, pirate raiders, Python freighters). NOTE: an earlier version of this entry claimed an eight-ship named Oolite roster (Sidewinder / Krait / Mamba / Adder / Boa). That roster does not exist — `mods/core/ships/ships.ron` defines six ships and `HullShape` has two variants. Named hulls are open work; see "richer hull meshes" below. (Ships are no longer data-driven in *appearance only* — near-term item 2 wired hull, shield, speed and thrust through from `ShipDef` — but the named Oolite roster is still open.) HUD: an instrument cluster (speed/throttle/hull/shield gauges), a locked-target panel with the target's hull/shield bars, centre-zero roll/pitch indicators, a compass blip pointing to the station, and a centre gunsight; text reduced to nav/jump/market. `combat::Health` gained `max_hull`/`hull_frac` (unit-tested). Bevy wiring compile/clippy-checked.

      - [x] Missiles & ECM (Oolite combat layer): lock + fire a homing missile (`M`) from a bought rack's stores (rearmed, for a price, at the outfitter); tested guidance (`targeting::home_missile` — hits stationary/crossing targets, constant speed, sluggish = dodgeable); hostiles fire missiles back on a stagger; `E` ECM detonates all incoming. HUD shows stores + ECM readiness.

      - [x] Fuel-limited hyperspace + refuel, torus drive / fuel injectors, and legal status / bounty. Rules in a tested `nav` module (jump cost by distance, affordability, Clean/Offender/Fugitive thresholds). Jumps spend fuel and are refused if the tank is short; `J` engages the **free** torus drive, a fast cruise dropped by proximity mass-lock, and `I` the fuel **injectors** — a bought combat boost that burns fuel and works inside mass-lock. Refuelling is now bought at the outfitter rather than given away on docking. Attacking the navy raises a bounty and a wanted pilot is hunted by the police. FUEL gauge + legal-status readout on the HUD.

      - [x] Cargo canisters + scooping: destroyed pirates spill drifting canisters (deterministic loot); flying over them scoops the cargo into the hold via a new authoritative `Command::ScoopCargo` (free, hold-capped, unit-tested), closing the kill -> scoop -> sell loop — with a **cargo scoop** fitted, which is the item that makes a kill a payday. HUD shows a `CARGO used/cap` readout.

      - [x] Weapon subsystems + a beam laser: tested laser-temperature/overheat model (`weapons::WeaponHeat` — fire builds heat, overheats and cuts out until cool), a `TEMP` HUD gauge, per-weapon heat, and a continuous beam laser (hitscan in a forward cone, rendered as a bar).

      - [x] Improved ship rendering: metallic hulls + tail engine glows on combat ships.

      - [ ] More Oolite features (candidates): witchspace/misjump, shootable traders (so attacking them is also a crime), richer hull meshes / subentities, ship damage that needs *repairing* rather than only regenerating. Station equipment shipped as the outfitter; fuel scooping from stars is called out as near-term work above, because it is the one rung of Elite's ladder with no counterpart here.

      - [ ] Further combat-feel + HUD/visual tuning from playtesting on a display (gauge/compass sizing and placement).

### Modding / scripting

- [ ] Mod-scripting runtime plugging into the `NamedRegistry` layer. Engine chosen: **Rhai** (pure Rust, sandboxed by construction, operation-limited) over Lua/WASM — see `drift-script` for the rationale; `wasmi` is the determinism-hardened swap-in behind the same layer if lockstep-across-clients is ever needed. #in-progress

      - [x] `drift-script` crate: `ScriptedPricing` (a Rhai-authored market pricing strategy), sandboxed + fuel-limited, with tests proving determinism, runaway-termination, error containment, and no ambient access.

      - [x] Wire into the pricing layer: `PricingStrategy::Scripted(u32)` + `PricingSet` (name registry bundled with the compiled script table); `register_script` adds a named scripted strategy, the world keeps the table and dispatches it each repricing tick. A system can now name a scripted strategy exactly like a built-in; an end-to-end test drives a market's prices from a Rhai script.

      - [x] Load `.rhai` scripts declared in a mod manifest (schema + loader), so a mod adds behavior from disk. A `[[scripts]]` manifest table (`name`, `path`, `kind`) declares a named strategy; the loader reads the `.rhai` from disk, enforces unique names, rejects a name that shadows a built-in, and folds the declared names into the pricing set it validates systems against. `Registry::scripts()` carries the source; `drift_economy::pricing_for(&registry)` compiles them into the strategy set (built-ins + scripts) at `Session` build (failing the build on a compile error). A system now selects a disk-authored scripted strategy by name with no programmatic registration; end-to-end and loader tests cover the happy path and every failure mode.

      - [ ] More hooks (trader AI, event rules) on the same layer. The `ScriptKind` enum and the `[[scripts]]` schema are the extension point.

### Content and balance

- [ ] Larger galaxy: more commodities, ships, and systems. #in-progress

      - [x] A procedural generator for scale (REVIEW.md 3.7): `drift-cli generate` builds a validated galaxy of any size from a seed.

      - [x] **Illegal** commodities for a smuggling axis (REVIEW.md 3.5): narcotics and firearms, traded where the government is thin.

      - [ ] More ships and hull shapes; more of the chain (a second tier of manufactured goods).

- [ ] Deepen the economy further (the core differentiator). #in-progress

      - [x] Endogenous manufacturing capacity: transformer industries carry a slow capital stock that invests/disinvests with their processing margin and scales throughput on top of the price elasticity. Capital is sticky (eases at 0.02/tick vs prices at 0.2), giving supply a lagged, path-dependent response that settles into a new interior equilibrium (manufacturing capacity ~2x, intermediate goods bid up). Lives in `production.rs` (`capacity_target`/`eased_capacity`/`recipe_margin`/ `has_capacity`), rides on `Snapshot`, and is covered by unit tests plus an end-to-end "invests and settles" convergence test.

      - [ ] Further mechanisms (trade frictions/tariffs, consumer income dynamics).

## Low

### 3-D flight/combat (Bevy) — see [docs/dev/flight-combat.md](docs/dev/flight-combat.md)

- [ ] M4 — real-time multiplayer flight (prediction/rollback; much later, separate).

### Multiplayer

- [ ] Snapshot delta encoding + interest management (needed only at scale).

- [ ] Client prediction / rollback (needed only for a real-time flight layer).

- [ ] Optional hardening: generational `TraderId` (the current monotonic, never-reused id is already ABA-safe; revisit only if it becomes a bottleneck).

### Observability and tooling

- [ ] Richer event set (large NPC trades, reinforcements) and optional event-to-file.
