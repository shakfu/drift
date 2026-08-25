# Drift — project review

Review date: 2026-08-25. Commit `9fabed7` ("improved combat"), branch `main`, clean tree.

Focus per the brief: **what would make this as fun as Elite, or more.** Engineering findings are included where they gate that goal.

> **Status note (added after the review).** The body below is left as the dated > snapshot it was. Actioned since: > > - **Section 6.1 — the game had no compile coverage.** Fixed. `make check-gui` and >   `make lint-gui` build the Bevy client, `make test` and `make check` take >   `check-gui` as a prerequisite, and CI installs the Bevy Linux deps. Turning gui >   lint on immediately surfaced both clippy findings named in section 6.3 (the >   duplicated attribute and a complex query type); both are fixed. The binary now >   builds, launches, and runs clean. > - **P0.3 — the journey.** Implemented. The station moved from 70 units to 12 km >   down an inbound corridor from the witchpoint; mass-lock became proximity-based; >   the torus drive became free; agents are strung along the lane. Section 3 row 3 >   and section 5's P0.3 are therefore out of date. See CHANGELOG.md and TODO.md. > - **Section 7 — documentation accuracy.** The Makefile control help, the `F`/`A` >   fire key, and the eight-ship Oolite roster claim are corrected. > > Not yet actioned: the correctness defects in section 6.3, everything else in > section 5, and — importantly — **nobody has played the corridor.** Its constants > were chosen analytically. See the first item in TODO.md.

---

## 1. Method and what could not be verified

Read: `README.md`, `TODO.md`, `CHANGELOG.md`, `docs/dev/*`, all 12 crates' sources (18,311 lines), the bundled `mods/core` content, both scenarios, and the CI workflow.

Ran:

- `cargo test --workspace` — **203 tests, 0 failures.** The suite is green.

- `cargo check -p drift-flight --features gui` — **could not complete in this environment**: `libudev-sys` fails at `pkg-config` (missing `libudev.pc`).

That second result is the most important process finding and is expanded in section 6.1. Its consequence for this review: **every statement about how the game *feels* is inferred from source constants and control flow, not from play.** Where I assert a feel problem I give the numbers it is derived from, so the inference is checkable. I have not seen a frame of this game render.

---

## 2. Verdict

Drift is two well-built halves that do not yet need each other, and neither half is the thing that makes Elite fun.

The **economy** is the strongest work in the repository and is materially deeper than Elite's — endogenous manufacturing capital, price-elastic demand, risk-adjusted NPC routing, multi-tick encounters, all deterministic and heavily tested. The **flight layer** has a correct and well-factored kinematic/gunnery core: the lead-intercept solver in `targeting.rs` is the right mechanic, correctly derived, and tested by the only test that matters (projectile and target coincide at `t`).

But the pilot cannot see the economy, cannot move it, and the economy cannot threaten the pilot in the cockpit. And the flight loop is missing the specific mechanism Elite used to hold players for months: **a purchasable ratchet.** There is no equipment, no shipyard, no rank, and — decisively — **no save**. `start_session` (`crates/drift-flight/src/main.rs:529`) hardcodes seed 42, Lave, 5,000 credits, every run. Progress cannot accumulate across sessions, so no progression system can exist even in principle until that changes.

The honest summary: this is an excellent *simulation* with a competent *tech demo* attached to it. Making it fun is not a matter of more simulation.

---

## 3. What Elite's fun actually was — scored against Drift

Elite's compulsion did not come from its economy (a lookup table plus a random fluctuation) or its graphics. It came from nine mechanisms. Scored below.

| # | Elite mechanism | Drift status | Where |
|---|---|---|---|
| 1 | **Equipment ratchet.** A known price ladder — cargo bay, fuel scoop, ECM, beam laser, energy unit, docking computer, galactic drive, military laser — that visibly changes where you can survive. | **Absent.** All 4 weapons, missiles, ECM available free at tick 0. Nothing to buy. | `main.rs:297` (`WEAPONS`), `main.rs:1043` |
| 2 | **Rank ladder.** Harmless -> Elite on an exponential kill count. The only score. | **Absent.** Bounty and legal status exist; no combat rating. | `nav.rs:38` |
| 3 | **The journey.** Arrive at the witchpoint, cruise a long way in, get intercepted, then dock. | **Absent.** Station sits 70 units out; planet at 150; `MAX_SPEED` 140 u/s; torus 620 u/s. The whole system is ~2 seconds wide. `RADAR_RANGE` is 500 — three times the playable volume, so the scanner can never discover anything. | `main.rs:98`, `flight.rs:19`, `main.rs:76,88` |
| 4 | **Docking as a skill test**, which is *why* the docking computer was worth 1,500cr. | **Absent.** Fly within 20 units, press Space. No slot, no alignment, no rotation match, no failure state. | `main.rs:1024-1050` |
| 5 | **Contraband and the law.** 3 of 17 goods illegal; police scans; margin scales with jeopardy. | **Absent.** 5 commodities, all legal. No smuggling axis at all. | `mods/core/commodities/commodities.ron` |
| 6 | **System legibility.** Economy x Government x Tech Level x population x a flavour line. The player reads three tokens and knows the whole trip. | **Partial.** Industries and a `danger` scalar. No tech level (so no equipment gating), no government (so no law variance), no flavour text. Economically deeper, but far less legible at the point of decision. | `mods/core/systems/systems.ron` |
| 7 | **Scale and discovery.** 2,048 systems from a seed. | **8 systems**, hand-authored. | same |
| 8 | **Energy as one contested resource.** Shields, lasers and ECM all drew from one bank, so every trigger pull was a decision. | **Absent.** Hull, shield and laser heat are three independent pools that never compete. Firing costs nothing but heat; ECM costs nothing but a 2.5s cooldown. | `combat.rs`, `weapons.rs`, `main.rs:72` |
| 9 | **NPCs with self-preservation and personality.** Ships fled when hurt (the reason injectors mattered); traders, pirates, police and hunters behaved differently. | **One behaviour.** Close to 35 units, orbit, fire on a 1.15s timer, die. Never flees, never surrenders, never scoops, never breaks off. | `main.rs:1388-1460` |

Plus two Elite properties with no line in the table because they are absolute: **audio** (Drift has none) and **saving at the station** (Drift has none).

**Score: 0.5 of 9 mechanisms present.** Everything Drift has built beyond Elite — the capital-stock model, futures, elastic demand — sits underneath a cockpit that cannot express any of it.

---

## 4. The central diagnosis: the firewall became a wall

`docs/dev/flight-combat.md` is right that the sim must stay authoritative and that the renderer must not mutate it. That design decision is sound and should be kept. But the *implementation* has confused "the sim is authoritative" with "the sim and the cockpit share almost no state." Concretely:

- **The cockpit ignores ship data.** Every pirate is `Health::new(40.0, 20.0, 1.0)` and every navy ship `Health::new(55.0, 30.0, 1.5)` — hardcoded, identical, with no reference to `ShipDef.hull` or `ShipDef.combat`, which already exist and are already loaded (`main.rs:1329`, `main.rs:1374`). A Python freighter and a Sidewinder raider are equally tough. Ships are data-driven in *appearance only*. This is the single cheapest large fun win in the repository: the data is there.

- **NPC ships do not obey the flight model.** `hostile_ai` and `ally_ai` write `flight.0.velocity = velocity; flight.0.position += velocity * dt` (`main.rs:1433`, `main.rs:1517`), bypassing `Ship::step` entirely. Enemies therefore have zero inertia — they change direction instantly at 40-78 u/s. Elite dogfights are about momentum and the overshoot; an opponent that cannot overshoot cannot be out-flown, only out-shot.

- **Ambient traders are furniture.** `refresh_agents` despawns and respawns every trader entity *every frame* and parks each at a hash of its id (`main.rs:1169`, `agent_pos` at `main.rs:2074`). They never move, never trade, never react, and cannot be shot. The living galaxy is invisible from the cockpit.

- **The player cannot move the economy in any way they can perceive.** Buying and selling goes through the pipeline correctly, but the only view of the market is a text list while docked. No price history, no stock-vs-equilibrium indicator, no news feed — even though `SimEvent` already carries exactly the material a news feed needs (ambushes, shortages, navy actions, reinforcements).

- **The cockpit's results barely reach the sim.** A downed ally is local-only by design (`cull_dead`, `main.rs:2001`), so navy attrition never reflects the fight you just fought in. Your kills pay a flat 500cr bounty regardless of the ship destroyed.

The fix is not to weaken the firewall. It is to **widen the read channel** (the cockpit should render sim state, not stand-ins for it) and **widen the command channel** (more player actions become validated `Command`s).

---

## 5. Prioritised plan

Ordered by fun-per-unit-effort. P0 is what turns this into a game people finish a session of; P1 is what makes them start a second one; P2 is scale.

### P0 — the loop (nothing else matters until these land)

**P0.1 Persistence.** `Session` already has a serializable `Snapshot`. Add save-on-dock / load-on-start for the snapshot plus cockpit state (fuel, ammo, bounty, equipment). Without this, no progression mechanic can function. Smallest item on this list, largest unlock.

**P0.2 The equipment ratchet.** The highest-value single feature in this document.
- New `EquipmentDef` in `drift-data` (id, name, price, `tech_level`, slot, effect), loaded from `mods/core/equipment/*.ron` like everything else.

- New `Command::BuyEquipment` / `SellEquipment`, validated at the tick boundary.

- Start the player with a **pulse laser only**. Beam laser, cannon, scatter, ECM, each missile, extra shield, cargo bay expansion, fuel scoop, docking computer, injectors all become purchases. `Tab` cycles what you *own*.

- Gate availability on the destination's tech level (P1.3), so equipment is a reason to travel and a reason to survive the trip to a high-tech world.

Charge for refuel and rearm while you are here: `dock_input` currently sets `missiles.ammo = PLAYER_MISSILES; fuel.0 = MAX_FUEL` for free (`main.rs:1043-1046`), which removes the economic weight from every flight decision.

**P0.3 Restore the journey.** Move the station to ~30,000 units and the planet beyond it; spawn arrivals at a witchpoint at the far edge. Make the torus drive the only practical way to cross the gap, and make it mass-lock (the code already models mass-locking as a concept). Then place pirate interceptions *along the cruise*. This single change converts every arrival from a non-event into Elite's actual per-system rhythm — and it makes the scanner meaningful, since contacts would enter from beyond its range rather than being permanently inside it.

**P0.4 Manual docking.** Slot alignment against a rotating station, with roll matching and a collision failure. Then sell a docking computer. Elite's most-loved tension moment and its most-loved purchase are the same feature; Drift has neither half.

**P0.5 Combat rating.** Kills accumulate a rating on an exponential ladder, displayed on the HUD and persisted. It is 40 lines and it is the reason to fight when trading pays better.

### P1 — depth

**P1.1 Data-driven combat stats.** Build flight-layer `Health`, max speed, turn rate and weapon damage from `ShipDef.hull` / `ShipDef.combat`. Makes the ship roster mean something and makes a Python ambush feel different from a Sidewinder's. Very low cost — the data is already loaded and already validated.

**P1.2 Contraband.** Add illegal commodities (the classic three), a police scan on approach to the station in lawful systems, contraband seizure and a bounty on discovery, and a jettison key. This is the highest-margin risk in Elite and the economy engine can carry it today with no structural change.

**P1.3 System character.** Add `tech_level` and `government` to `SystemDef` and a generated one-line description. Government drives pirate density and police response; tech level gates equipment and ship availability. This is what makes a galaxy map readable rather than a list of eight names.

**P1.4 Unify the combat resource.** One energy bank feeding shields, lasers and ECM, recharging from the drive. Converts "hold A until the temperature gauge stops you" into a real tactical decision, and creates a natural upgrade (extra energy unit).

**P1.5 Give the AI a survival instinct.** Break off below ~30% hull, run for a jump, call for help, scoop cargo, vary by ship class, and let a wing coordinate rather than all orbiting the same target. Pair with inertia (section 4) so enemies overshoot. Fleeing enemies are also what makes injectors and missiles worth their money.

**P1.6 Audio.** Engine tone by throttle, laser, hit, explosion, scanner ping, docking music, hyperspace. Cheap relative to its effect on perceived quality.

**P1.7 Make the economy visible from the cockpit.** Market screen with stock vs equilibrium and a price sparkline; a station news ticker built from the `SimEvent` log the sim already produces ("Xexedi fabricators idle — alloys short"). This turns existing dead simulation output into content at near-zero simulation cost, and it is the only way the deep economy ever becomes a selling point.

### P2 — scale and polish

- **Procedural galaxy** (hundreds of systems from a seed, generated into a `Registry` through the existing loader) — restores discovery.

- **Live in-system traders** that fly, dock, and can be shot (with attacking them a crime) — replaces the furniture.

- **Hand-authored set-piece missions** on the Rhai seam — Elite's Constrictor was memorable precisely because everything around it was procedural.

- **Hull variety**: `HullShape` currently has exactly two variants, `Dart` and `Freighter` (`drift-data/src/ship.rs:36`), and `ships.ron` defines six ships. See section 7 on the documentation that claims otherwise.

- **Split `main.rs`** (see section 6.2).

### Explicitly defer

**M4 (real-time multiplayer flight, prediction/rollback).** It is the most expensive item on the roadmap and it adds no fun to a single-player loop that does not yet have equipment, a journey, or a save file. Deferring it is the largest budget release available.

---

## 6. Engineering findings

### 6.1 The game binary has no compile coverage anywhere (severity: high)

`make test` runs `cargo test --workspace` and `make lint` runs `cargo clippy --workspace --all-targets`. Neither passes `--features gui`. The `drift-flight` binary declares `required-features = ["gui"]`, so **the 2,899-line Bevy application — the entire game — is skipped by both.** CI runs exactly those two targets, and its apt list does not include `libudev-dev`, so CI could not build it even if asked.

`crates/drift-flight/src/lib.rs` (the tested, engine-agnostic models) is a genuinely good split, and the 203 green tests cover it well. But the code that composes those models into a game — every system, every wiring decision, every gameplay constant — is verified by nothing. Against `CLAUDE.md`'s zero-tolerance testing rule, this is the largest gap in the project.

Recommended: add `libudev-dev`, `libasound2-dev`, `libwayland-dev` (and the usual Bevy Linux set) to CI, add `cargo check -p drift-flight --features gui` to `make check`/`lint`, and make `make test` fail if it does not compile. Separately, moving the systems out of the binary into a `gui` library module would let a headless Bevy `App` unit-test them (spawn, tick, assert), which is the only way gameplay logic in this layer becomes testable at all.

### 6.2 `main.rs` is 2,899 lines in one file (severity: medium)

Roughly 50 systems in a hand-chained `Update` tuple, nested three deep with a comment explaining that Bevy's chained-tuple impls top out at 20 (`main.rs:471-521`). Fun comes from iteration speed, and this file is where all the iteration has to happen. Split into plugins (`FlightPlugin`, `CombatPlugin`, `HudPlugin`, `TradePlugin`, `SceneryPlugin`) with explicit `SystemSet` ordering instead of one global chain.

### 6.3 Correctness defects

| Severity | Finding |
|---|---|
| Medium | **Scooped cargo is silently destroyed.** `scoop_cargo` (`main.rs:1858`) checks for room once, then despawns *every* canister in radius after queueing a command for each. The sim scoops `fits.min(qty)` (`world.rs:1193`) — so a 3-unit canister into a 1-unit hold loses 2 units, and a second canister in the same frame is lost entirely. Fix: track remaining capacity client-side, or defer despawn until the command is confirmed. |
| Medium | **Fuel is debited before validation.** `jump_input` (`main.rs:1132`) subtracts jump fuel and *then* queues `Command::Jump`. Any rejection leaves the tank short with the player still in system. Fix: debit on observed arrival, or model fuel in the sim. |
| Medium (multiplayer only) | **`DestroyedPirate` does not check locality.** `world.rs:1100` resolves the pirate anywhere in the galaxy and pays the bounty; no check that the pirate is in the claiming trader's system. Combined with `ScoopCargo`, which accepts an arbitrary commodity and quantity from the client, the pipeline is *deterministic* but not *authoritative* — a modified client mints credits and cargo at will. This does not matter in single-player, but the README sells "server-authoritative multiplayer," and that claim does not currently hold. A one-line system check fixes the first; the second needs the server to know canisters exist. |
| Low | **Duplicated attribute.** `#[allow(clippy::type_complexity)]` appears twice on `ally_ai` (`main.rs:1462-1463`). |
| Low | **Per-frame entity churn.** `refresh_agents` despawns and respawns all ambient traders every frame (`main.rs:1169`). |
| Low | **Loot is arbitrary.** Dropped commodity is `CommodityId(seed % commodity_count)` (`main.rs:1990`) — deterministic, but unrelated to what the pirate could plausibly be carrying or to what is valuable where you are. Drop from the victim's actual hold, or weight by value. |

### 6.4 What is genuinely strong

Worth saying plainly, because it is unusual:

- **The engine-agnostic model split.** `flight`, `targeting`, `weapons`, `nav`, `combat` and `scene` carry the load-bearing logic with no engine dependency and are properly tested. Most hobby game code cannot be tested at all; this can.

- **`firing_solution`.** The quadratic intercept solver is correct, handles the degenerate and no-solution cases explicitly, and — critically — is tested by *self-consistency* (projectile and target coincide at `t`), not by a golden value. That is the right test.

- **The economy.** Endogenous capital with sticky adjustment, price-elastic demand producing an interior equilibrium, and risk-adjusted routing are all real economics, correctly reasoned about in the comments, and covered by convergence tests. It is more sophisticated than anything in Elite or Oolite.

- **Determinism discipline and the command pipeline.** The seam is clean and the content-hash handshake is the right way to fail a mod mismatch.

---

## 7. Documentation accuracy

The prose over-claims relative to the content, in ways that will mislead a contributor:

- `TODO.md` claims "a **roster of the main Oolite ships** as procedural faceted hulls (Cobra Mk III / Viper / Sidewinder / Krait / Mamba / Adder / Python / Boa)." `ships.ron` defines six ships (`cobra_mk3`, `python`, `shuttle`, `pirate`, `escort`, `navy`) and `HullShape` has two variants. Five of the eight named ships do not exist.

- The `Makefile` `play` target documents "W/S thrust, arrows pitch/yaw, Q/E roll", contradicting the actual Oolite scheme implemented (arrows roll/pitch, `,`/`.` yaw). `TODO.md` says fire is `F`; the code binds `KeyCode::KeyA`.

- `README.md` describes "**Real-time combat, Elite-style**" with cargo, missiles and the navy fighting alongside — accurate as a feature list, but it reads as a finished game. Given section 6.1, a reader should be told the flight client is unverified on a display; `TODO.md` says this for `drift-client` but not for `drift-flight`.

---

## 8. Alternative framings

Per the request to always offer at least one. Two, and I disagree with the obvious one.

**Framing A (the obvious one): "add Elite's missing features."** That is what section 5 is. It is correct but incomplete, because it treats the deep economy as a sunk cost to be worked around.

**Framing B (mine): the simulation budget is misallocated, not insufficient.** Elite's economy was a lookup table; its fun was entirely in the pilot's minute. Drift has inverted that ratio — the majority of its engineering sits in a simulation the player can neither see nor influence. There are two coherent exits:

- **B1 — make the economy playable.** Commit to "Elite with a real economy" as the actual pitch, and spend the next tranche on *legibility and agency*: price history and stock-vs-equilibrium in the market screen, a station news feed off the existing `SimEvent` stream, visible consequences when the player corners a market or clears a pirate route, and contracts that reference real shortages by name. This is cheap (the simulation output already exists; only the presentation is missing) and it is the only version of this project that is *not* a worse Oolite.

- **B2 — accept the economy as backdrop** and put everything into the cockpit, treating the sim as a well-built content generator.

I would take **B1 plus P0**. P0 is non-negotiable in either case — no amount of economic depth substitutes for a save file and something to buy. But B1 is where Drift becomes a game that has a reason to exist alongside Oolite, and it is strikingly cheap relative to what has already been built.

**A third framing, briefly:** the multiplayer track and the flight track are competing for one budget and neither is finished. Finishing one is worth more than advancing both.

---

## 9. Open questions for the author

1. Is the target single-player Elite-with-an-economy, or a persistent multiplayer galaxy? The answer changes P0 ordering completely, and the roadmap currently pursues both.

2. Is the 8-system hand-authored galaxy a deliberate scope choice (a testbed for the economy) or a placeholder? If deliberate, several P1/P2 items are wasted effort.

3. Was the flight client ever run on a display? Everything in section 3 about feel is inferred from constants; a single playtest would confirm or refute the journey, docking and inertia findings faster than any amount of reading.

4. Is the intent that the flight layer stays client-authoritative for the player's fight? If multiplayer is real, section 6.3's authority gap has to be designed out, and that is a larger change than it looks.

---

## 10. If only three things get done

1. **Save the game** (P0.1) — nothing else can accumulate without it.

2. **Something to buy, and a reason you cannot buy it yet** (P0.2 + P1.3).

3. **Restore the journey** (P0.3) — it converts an empty 2-second box into the place where all of Elite's tension actually happened.
