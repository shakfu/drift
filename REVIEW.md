# Drift vs. Elite — a feature-gap analysis

Analysis date: 2026-08-31. Commit `e29a7ee` ("snap"), branch `main`, clean tree.

**Question answered:** what is in *Elite* (and its faithful descendant *Oolite*, which
Drift's cockpit explicitly imitates) that is **not** in Drift?

This replaces the 2026-08-25 project review. That document was a general engineering
and design review; this one is scoped to the feature gap, re-derived from the sources
at `e29a7ee`. The three correctness defects it raised are re-verified and carried
forward in section 6 so `TODO.md`'s reference to them still resolves.

> **Status note (added after the review).** The body below is left as the dated
> snapshot it was, so the reasoning stays checkable against the commit it was made
> at. **Everything in section 5 (items 1-7) and everything in section 6 has since
> been implemented**, and the scoreboard in section 2 is therefore out of date.
> See `CHANGELOG.md` for what landed and `TODO.md` for what is left.
>
> Section 1's caveat is now *half* lifted. The game **launches and renders** — the
> cockpit, the HUD, the gauges and the corridor have been seen on screen, which had
> never happened when this review was written. (It appeared not to run because a
> debug build of wgpu asks the Vulkan loader for a validation layer that is not
> installed here; the instance then fails to create and Bevy reports "Unable to
> find a GPU" after silently falling back to a GL path that cannot compile one of
> its compute shaders. `make play` sets `WGPU_VALIDATION=0` and it runs on the
> discrete GPU.)
>
> But it still has not been **flown**. Every new constant — docking tolerances, the
> energy bank's recharge rate, the equipment prices, the rating ladder — was chosen
> analytically, exactly like the corridor's constants before them. That is the
> first item in `TODO.md`, and it is still the most important one.

---

## 1. Method

Read at `e29a7ee`: all 12 crates (18,432 lines), `mods/core` content, both scenarios,
and the four dev docs. Every gap below cites the file and line that establishes it.

**Not verified by play.** The GUI client was not launched for this analysis, so every
statement is about *what exists in the code and data*, not about how it feels. A
"present" verdict here means the mechanism is implemented, not that it is tuned —
`TODO.md`'s first item still stands: nobody has flown the corridor.

---

## 2. Scoreboard

Elite's hold on players came from a small number of mechanisms. Scored against Drift
as it stands today:

| # | Elite mechanism | Drift | Evidence |
|---|---|---|---|
| 1 | **Persistence — save at the station** | **Absent** | `main.rs:572` |
| 2 | **Equipment ratchet** — a price ladder you climb | **Absent** | `main.rs:335`, `main.rs:1083` |
| 3 | **Combat rating** — Harmless → Elite | **Absent** | `nav.rs` has legal status only |
| 4 | **The journey** — witchpoint, long cruise, interdiction, dock | **Present** | `main.rs:110`, `main.rs:125`, `main.rs:137` |
| 5 | **Docking as a skill test** | **Absent** | `main.rs:1083` |
| 6 | **Contraband and the law** | **Partial** — law without contraband | `nav.rs:32`, `commodities.ron` |
| 7 | **System legibility** — economy × government × tech level | **Partial** — industries + `danger` only | `system.rs:16` |
| 8 | **Scale** — 2,048 procedural systems | **8**, hand-authored | `systems.ron` |
| 9 | **Energy as one contested resource** | **Absent** — three independent pools | `combat.rs`, `weapons.rs` |
| 10 | **NPCs with self-preservation** | **Absent** — one behaviour, never flees | `main.rs:1448` |
| 11 | **Audio** | **Absent** — no audio code in any crate | grep: no `AudioPlayer` |
| 12 | **Ships that differ in the cockpit** | **Absent** — data exists, unused by flight | `main.rs:1389`, `ships.ron` |

**4 of 12 present or partial.** The journey — the one mechanism landed since the last
review — is the biggest of them, and it activated four features (scanner, compass,
torus drive, mass-lock) that previously had nothing to do.

---

## 3. The gaps, in detail

### 3.1 Persistence — the gap that blocks the other gaps

`start_session` (`crates/drift-flight/src/main.rs:572`) hardcodes seed 42, ship
`core:cobra_mk3`, system `core:lave`, capital 5,000 — every launch, with no read of
any save file. Nothing anywhere in the workspace writes player progress to disk:
`Session::snapshot` (`crates/drift-sim/src/lib.rs:130`) exists and `Snapshot` is
serde-serializable, but no caller persists it.

Elite saved at the station, and that single fact is what made every other system
matter: the ladder you climbed stayed climbed. **Until this lands, no progression
mechanic can exist in Drift even in principle** — an equipment ladder, a rank, an
accumulated fortune all reset on exit. It is the smallest item here and the one that
unlocks the rest.

### 3.2 The equipment ratchet

Elite's compulsion loop was a known price list — cargo bay, fuel scoop, ECM, beam
laser, energy unit, docking computer, galactic drive, military laser — each purchase
visibly widening where you could survive.

Drift has none of it. All four weapons are a compile-time array
(`main.rs:335`) cycled freely with `Tab` (`main.rs:1618`); ECM, missiles and the
torus drive are on the ship at tick 0. Docking is not merely free but *generous*:
`dock_input` (`main.rs:1083`) refills missiles to `PLAYER_MISSILES` and fuel to
`MAX_FUEL` at no charge. There is no `EquipmentDef` in `drift-data`, no
`mods/core/equipment/`, no `Command::BuyEquipment`, no outfitter screen — a grep for
"equipment" across the workspace finds only two comments.

Consequence: money has almost nothing to buy. The economy — the strongest work in the
repository — produces credits the pilot cannot spend on capability.

### 3.3 Combat rating

Elite's title ladder (Harmless → Mostly Harmless → … → Elite) on an exponential kill
count was the *only* score in the game and the reason to keep fighting. Drift tracks
kills into `piracy_stats.pirates_destroyed` and pays a bounty
(`world.rs:1100-1113`), and tracks the player's *legal* standing
(`nav.rs:32`, Clean / Offender / Fugitive) — but there is no combat rating, no title,
and nothing on the HUD that grows monotonically with skill.

### 3.4 Docking as a skill test

`dock_input` (`main.rs:1083`): fly within `DOCK_RANGE` (20 units) of `STATION_POS`
and press Space. No slot to thread, no alignment check, no rotation match, no failure
state — despite the station being modelled as a rotating Coriolis with an actual
docking slot (`coriolis_mesh`, `main.rs:2748`) and rolling about its docking axis
(`StationSpin`, `main.rs:180`).

This matters twice over: Elite's docking was a genuine skill gate, *and* it was the
reason the 1,500 cr docking computer was the most satisfying purchase in the game. No
skill test, no reason for the item — so 3.2 and 3.4 are one design problem.

### 3.5 Contraband and the law

Elite ran 3 of its 17 goods illegal, with police scans on approach; margin scaled
with jeopardy, which is what made the trade loop a *risk* decision rather than an
arithmetic one.

Drift has the law half and not the contraband half. Legal status exists and the navy
reacts to it (`nav.rs:32`, `main.rs:1997-2015`: 6 bounty points per shot that strikes
a navy ship), but all five commodities are legal (`mods/core/commodities/commodities.ron`
— no `illegal` field exists in the schema at all), and there is no scan mechanic.
Every cargo decision is therefore pure margin: nothing you can carry is itself a risk.

### 3.6 System legibility

Elite's system description packed Economy × Government × Tech Level × population ×
one flavour line. Three tokens told a player the whole trip: what to buy, how likely
the police were to matter, what equipment was for sale.

`SystemDef` (`crates/drift-data/src/system.rs:16`) carries `industries`,
`connections`, `initial_stock`, `pricing` and a scalar `danger`. No tech level — so
there is nothing for an equipment ladder to gate against (3.2 needs this). No
government — so law does not vary by destination (3.5 needs this). No flavour text.

Drift's economy is *deeper* than Elite's lookup table (endogenous capital, elastic
demand, NPC routing) and simultaneously *less legible* at the moment of decision,
which is the moment that matters.

### 3.7 Scale and discovery

8 hand-authored systems (`mods/core/systems/systems.ron`) against Elite's 2,048
generated from a seed per galaxy. Drift already has the machinery — `DetRng` in
`drift-core`, a fail-fast link-time validator — so this is a generator, not an
architecture change. But note the tension: Drift's systems are hand-placed *because*
the production chain requires producers to be graph-adjacent to consumers (see the
header comment in `systems.ron`). A generator has to satisfy that constraint, which
Elite's decorative economy never had to.

### 3.8 Energy as one contested resource

Elite fed shields, lasers and ECM from a single energy bank, so every trigger pull
was a decision made against your own survivability.

Drift has three pools that never compete: hull and shield in `Health`
(`combat.rs`, shield absorbs first and regenerates independently at
`shield_regen`), and laser heat in `WeaponHeat` (`weapons.rs`), with ECM on a
standalone 2.5 s cooldown (`ECM_COOLDOWN`, `main.rs:72`). Firing costs heat only;
heat harms nothing but your own rate of fire. There is no shared budget, so there is
no cockpit decision — only a rate limit.

### 3.9 NPCs with self-preservation

Elite's ships fled when hurt (the reason fuel injectors mattered), and traders,
pirates, police and bounty hunters behaved visibly differently.

`hostile_ai` (`main.rs:1448`) is one behaviour for every hostile: engage the nearest
enemy, hold station beyond `ENGAGE_RANGE`, close to 35 units, then orbit at 40 u/s
(sense alternating by id so a wing does not stack), firing on a 1.15 s timer inside
150 units. It never flees, never surrenders, never calls for help, never breaks off,
and never scoops. `ally_ai` is its mirror. Both write `flight.position` directly
rather than routing through `Ship::step`, so NPCs carry no inertia and cannot be
*out-flown* — only out-shot.

### 3.10 Audio

Elite's Attack of the Cobras and the docking Blue Danube are half of what people
remember. Drift has no audio whatsoever: no `AudioPlayer`, no `AudioSource`, no asset
directory, in any crate. Bevy ships the capability unused.

### 3.11 Ships that differ in the cockpit

`ships.ron` gives every hull a full combat block — `shield`, `shield_regen`,
`weapon_damage`, `weapon_range`, `weapon_cooldown`, `accuracy`, `acceleration` — and
`max_speed` up to 360. The registry loads and validates all of it, and the flight
layer renders each agent as its own silhouette from the `visual` block.

But the flight layer ignores the numbers. Every pirate is `Health::new(40.0, 20.0, 1.0)`
(`main.rs:1389`) and every navy ship `Health::new(55.0, 30.0, 1.5)` (`main.rs:1434`),
hardcoded; the player is `Health::new(120.0, 60.0, 2.5)` (`main.rs:1336`) regardless
of the Cobra's `hull: 100`. `MAX_SPEED` is a single 140.0 for everything that flies
(`flight.rs:19`), so `ShipDef.max_speed` never reaches the cockpit either.

Ships are data-driven **in appearance only**. In Elite a Sidewinder and an Anaconda
fought differently; in Drift they look different and fight identically. This is the
cheapest item on the list — the data is already loaded and validated.

---

## 4. Where Drift already exceeds Elite

Stated for balance, and because it shapes the ordering below:

- **A real economy.** Endogenous manufacturing capital, price-elastic demand, sticky
  prices, production chains (`ore → alloys → machinery → luxuries`), risk-adjusted
  NPC trader routing, futures and insurance. Elite's was a lookup table plus a random
  fluctuation.
- **Determinism end to end.** One seeded `DetRng`, a fixed tick, a serializable
  `Snapshot`, a byte-identical replay per seed.
- **Modding as a first-class seam.** RON content with fail-fast link-time validation,
  plus Rhai scripting (`drift-script`) sandboxed and operation-limited, with scripted
  pricing folded into `content_hash`.
- **A gimballed/fixed weapon distinction** and a correct lead-intercept solver
  (`targeting.rs`), tested where it counts.
- **Multiplayer groundwork** — `drift-proto`, `drift-server`, a content-hash
  handshake — that Elite never had.

The pattern: everything Drift has built beyond Elite sits *underneath* a cockpit that
cannot express it. The gaps in section 3 are almost all in the layer that connects
the two.

---

## 5. Suggested ordering

Ranked by unlock-per-unit-work, not by size of the gap:

1. **Persistence (3.1).** Smallest change, and a hard prerequisite for 2, 3 and 6.
2. **Data-driven combat stats (3.11).** The data is already there and validated;
   this is wiring, and it makes ship choice mean something immediately.
3. **Equipment ratchet (3.2)** — which needs **tech level (3.6)** to gate against,
   and gives the economy's credits somewhere to go.
4. **Manual docking (3.4)**, then a docking computer as its first real reward. Land
   it *after* the corridor is playtested and tuned, not alongside: two unfamiliar
   difficulty curves at once tells you nothing about either.
5. **Combat rating (3.3)** — cheap once persistence exists.
6. **AI self-preservation (3.9)** and **shared energy (3.8)** — the two that change
   how a fight *feels* rather than what surrounds it.
7. **Contraband (3.5)**, **audio (3.10)**, **procedural scale (3.7)** — real gaps,
   but none of them is what is currently holding the loop together.

---

## 6. Correctness defects carried forward

Re-verified as still live at `e29a7ee`. Referenced by `TODO.md`.

1. **Scooped cargo is partially destroyed when the hold is nearly full.**
   `scoop_cargo` (`main.rs:1934`) checks only that *some* room exists (`used < capacity`),
   then queues the canister's full `qty` and despawns it. `Command::ScoopCargo`
   (`world.rs:1179`) clamps to what fits (`scooped = fits.min(qty)`) and returns `Ok`.
   The difference vanishes with no message: fly over a 3-unit canister with 1 unit of
   room and 2 units are silently gone.

2. **Jump fuel is debited before the command is validated.** `jump_input`
   (`main.rs:1157`) subtracts `nav::jump_fuel_cost(dist)` from `Fuel` and *then*
   queues `Command::Jump`. If the sim rejects the jump, the fuel is spent anyway.

3. **`Command::DestroyedPirate` accepts a pirate anywhere in the galaxy.**
   `world.rs:1100` looks the pirate up by id across `self.pirates` with no check that
   it is in the trader's system. Harmless single-player; an authority gap the moment
   `drift-server` takes these commands from a client.

Also noted, trivially: the doc comment on `player_fire` (`main.rs:1628`) still says
the fire key is `F`; the code reads `KeyCode::KeyA` (`main.rs:1649`), and the module
header correctly says `A`.
