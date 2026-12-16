# drift

An initial Rust take on the Elite/Oolite space sim: **real-time piloted space combat and flight on top of a deep, deterministic trading economy and a mod system.** Drift began as a headless economy core and has grown into a 3-D flight client, a mod-scripting runtime, a player/mission/finance layer, and a server-authoritative multiplayer scaffold — all driven by one deterministic simulation.

The architecture keeps a hard line between two clocks. The **abstract galaxy simulation** is deterministic, headless, and testable — the source of truth for the economy, piracy, and every NPC agent. The **real-time flight layer** (the Bevy client) is where you personally fly and fight. The flight layer *reads* sim state and reports outcomes back only as validated commands, so the core stays byte-for-byte deterministic no matter what happens in the cockpit. This "two clocks, one authority" firewall is the structural design decision.

## What runs today

### The living economy (headless core)

A galaxy of star systems, each a specialized marketplace, is loaded entirely from mods. NPC traders arbitrage price differences between systems; their buying and selling is exactly what pulls prices back toward equilibrium. Left to run with no player, the economy settles into a stable, plausible price structure.

- **Dynamic supply/demand pricing** — prices follow stock relative to an equilibrium anchor, not fixed tables. Prices are sticky (eased toward target) to keep discrete trading from inducing boom/bust cycles.

- **Price-elastic demand** — consumers (population and refiners alike) buy less of a good when it is locally dear. This negative feedback caps scarcity prices at an interior equilibrium instead of pinning a chronically short good at its clamp.

- **Production chains** — `ore -> alloys -> machinery -> luxuries`, plus raw farming/mining and population consumption. Specialization creates the trade.

- **Endogenous manufacturing capacity** — factories are not fixed-rate. Each manufacturing stage carries a slow **capital stock** that invests when its processing margin (output value minus input cost) is fat and disinvests when it is thin, scaling throughput on top of the instantaneous price elasticity. Because capital is sticky, supply gains a lagged, path-dependent response — capital concentrates where value is added, bidding up intermediate goods until margins compress into a new interior equilibrium. Raw extraction and population demand stay fixed; only the transformer chain invests.

- **NPC trader economy** — greedy buy-low/sell-high agents whose flows self-correct shortages and gluts; idle traders deadhead toward opportunity rather than stranding at starved systems.

- **Risk-aware routing** — traders value a run by its risk-adjusted expected value, discounting profit by the destination's danger (`risk_aversion`). Cautious traders shun valuable cargo runs into lawless space: they lose far fewer ships (and end up richer), at the cost of underserving the frontier.

- **Persistent pirate fleets & bounties** — pirates are first-class roaming agents that congregate in lawless (`danger > 0`) systems, carry persistent battle damage between fights, and are periodically reinforced toward a target fleet size. A laden trader arriving at a pirate-held system may be ambushed; a victorious trader collects a **bounty** per kill. Danger is emergent — clear a route of pirates and it stays safe until they return — and a fully-safe galaxy never spawns any. Combat and economy are one system: losses choke frontier supply and push manufactured-goods prices up.

- **Escorts & navy patrols** — convoys can hire escort fighters that join the trader's side in an ambush, and a persistent navy fleet patrols the frontier: it hunts pirates where it finds them and defends traders under attack. Escorts charge a per-jump fee and the navy draws upkeep from a public treasury, so law enforcement is a real economic cost — an underfunded navy runs a deficit and shrinks under attrition.

- **Multi-tick running battles** — encounters play out over several economy ticks rather than resolving instantly. Each `Encounter` is serializable and steppable, with its own RNG; engaged patrols and traders are frozen until the fight completes, when the casualty/bounty/insurance/contract hooks fire.

- **Determinism** — a seeded RNG drives the whole simulation; the same seed produces a byte-identical run, with a serializable `Snapshot` for state dumps and resume.

### Play & flight

- **3-D flight (Bevy), Oolite-style** — fly your own ship in-system with **Oolite's flight model and controls** (inertialess flight in metres at Oolite's scale; roll/pitch on the arrows, yaw on `,`/`.`, a set-and-hold throttle, a free `J` torus-drive fast-cruise that mass-locks near enemies, and bought `I` fuel injectors that burn fuel and work *inside* mass-lock). You arrive at a **witchpoint 300 km out** and fly the **inbound corridor** to the station: about 27 seconds on the torus drive, 14 minutes on engines, and the stretch on which pirates interdict you — every contact inside scanner range mass-locks the drive, so the crossing is a gauntlet rather than a commute. **Docking is a skill test**: thread the slowly-rotating **Coriolis station**'s slot, nose down the axis, wings matched to the aperture, slow — get it wrong and you bounce off the hull for real damage, and the HUD names the one thing you have wrong. (A **docking computer** is on the ladder for when you have had enough of that.) **Hyperspace-jump between systems on a fuel budget** — jumps cost fuel by distance, are refused when the tank is short, and are charged only once the jump actually happens. A full **instrument HUD** frames the cockpit: a contact scanner, hull/shield/speed/throttle/fuel/laser-temperature/**energy** gauges, roll and pitch indicators, a compass to the station, a locked-target data panel, and a centre gunsight. Ship hulls are **data-driven** (`ShipDef.visual`) — and so is how they *fly*: hull, shield, top speed and thrust all come from the `ShipDef`, so a Python lumbers where a raider darts.

- **A career that persists** — **docking saves**, and launching resumes. A save carries the content fingerprint, scenario and seed it was made against and is refused rather than forced into a galaxy it does not fit; a resumed run is proved to continue byte-identically. That is what makes the rest of this a ladder rather than a sandbox.

- **The equipment ratchet** — a known price list you save toward, gated on each system's **tech level**, so the top rungs are a reason to fly somewhere. A new pilot has a pulse laser and nothing else. The cargo scoop (turns a kill into a payday), missile rack, heavy cannon, cargo bay extension, scatter laser, fuel injectors, ECM, docking computer and beam laser are all purchases — and fuel and ordnance are bought at the outfitter rather than handed out on docking. Equipment lives on the trader in the simulation, so a career's kit rides the save file and the network wire for free.

- **Real-time combat, Elite-style** — lock a target (`T`) and the HUD paints a reticle; lasers hit instantly, as in Oolite, so you put the nose on the target. Cycle the weapons you have bought (a **gimballed** Pulse that auto-tracks within a cone, a heavy fixed Cannon, a Scatter, and a rapid-fire **beam laser**), each with a **laser temperature** that overheats under sustained fire. Shields, lasers and ECM all draw on **one energy bank**, so every trigger pull is taken against your own shield recovery — the decision, rather than the rate limit, that made Elite's firefights tense. Hostiles have **nerve**: they break off and run when hurt, at a hull fraction that depends on the hull they fly, and they are flown through the same physics you are, at their own hull's turn rates, so they can be *out-flown* rather than only out-shot. The **navy fights alongside** you — but shoot the police and your **bounty** climbs Clean → Offender → Fugitive. A **combat rating** (Harmless → Elite, on a doubling kill count) is the score, and it persists.

- **Contraband and the law** — two of the seven goods are illegal, and worth what they are worth *because* carrying them is a crime. A navy ship that stays alongside you in a well-governed system runs your hold: contraband is seized and the bounty goes on your head. Anarchies do not scan, which is exactly where the contraband is traded. Systems read as places — economy, **tech level**, **government**, danger, and a line of flavour.

- **Sound** — synthesized at startup as in-memory WAVs (a laser is a falling square wave, an explosion is filtered noise), so the repository stays text and the audio is as deterministic as the rest of the simulation.

- **A galaxy from a seed** — `make generate` (or `drift-cli generate`) builds a validated galaxy of any size as ordinary RON content. The hard part is not scattering systems: Drift's traders move goods one jump at a time, so the generator's contract is that **every producer has a consumer one jump away**, asserted over hundreds of seeds. Tech level, government and danger fall out of distance from the galactic centre, so the frontier is poor, lawless, and where the contraband is.

- **Interactive trader (CLI)** — play the living galaxy as text: buy low, run cargo through pirate space, fight or flee, sell high, take out loans and contracts.

- **Missions & contracts** — a job board with delivery, courier, and bounty contracts on top of the economy plumbing.

- **Financial instruments** — loans (interest compounds; overdue loans are called), insurance (a premium buys a payout if your trader is destroyed), and cash-settled futures (long/short at spot, settled against the galaxy reference price at maturity).

- **Graphical observer & player client (egui)** — a live galaxy-map view of the running sim (systems coloured by danger, jump edges, animated ships, on-map combat flashes, a colour-coded event log) with a Pilot panel that drives launch/buy/sell/jump/retire through the command pipeline.

### Platform

- **Data-driven mods** — all content (commodities, recipes, systems, ships) is authored as RON and loaded through a mod-loader with dependency ordering, explicit override rules, and fail-fast link-time validation.

- **Mod scripting (Rhai)** — a sandboxed, fuel-limited scripting runtime (chosen over Lua/WASM for being pure-Rust and sandboxed by construction). A Rhai-authored pricing strategy plugs into the same name layer as the built-ins: a system can name a scripted strategy exactly like `supply_demand_v1`. Scripts are declared in a mod's manifest (`[[scripts]]` with a `name`, a `.rhai` `path`, and a `kind`) and loaded from disk, so a mod adds behavior without any code change; the loader validates the script names against what content references, fail-fast like the rest of the content pipeline.

- **Server-authoritative multiplayer** — a networked server (`drift-server`: TCP + length-prefixed JSON over the command pipeline) and a networked client that mirrors an authoritative `WorldView` and renders server broadcasts. On connect the client presents a **content fingerprint** and the server refuses a mod mismatch, so a divergent client fails loudly instead of silently desyncing. The player client drives a single command sink whether it is a local session or a server.

## Workspace

| Crate           | Responsibility                                                        |
|-----------------|-----------------------------------------------------------------------|
| `drift-core`    | Primitives: typed ids + interning, deterministic RNG, tick, money, the `Step`/`SimContext` layer, and the `NamedRegistry` plugin layer. |
| `drift-data`    | The moddable content schema (pure serde defs).                        |
| `drift-mods`    | The mod-loader: discover, order, merge, and link content into an immutable `Registry`. |
| `drift-economy` | The simulation: markets, pricing, production, NPC traders, piracy, contracts, and finance — the `World`. |
| `drift-combat`  | 2-D combat model: factions, targeting AI, hitscan weapons, shields, and serializable multi-tick encounter resolution. |
| `drift-script`  | The mod-scripting runtime (Rhai): sandboxed, fuel-limited strategies plugging into the name layer. |
| `drift-sim`     | Session/driver façade owning a `World`: loading, command application, ticking, event draining, snapshots. |
| `drift-proto`   | The client/server wire contract (`WorldView`, snapshots, events, commands). |
| `drift-server`  | The authoritative networked host (TCP, std threads, no async).        |
| `drift-cli`     | Driver: `validate`, `run`, `inspect`, `battle`, and `play` (interactive). |
| `drift-client`  | Graphical observer + player client (egui/eframe): galaxy-map view and a Pilot panel over the command pipeline. |
| `drift-flight`  | The 3-D flight/combat client (Bevy): in-system real-time flight, trading, and combat, behind a `gui` feature. |

## The plugin layer

Behavior that mods may vary is referenced from content by *name* (`pricing: "supply_demand_v1"`) and resolved through a registry of strategies. The loader validates those names against what the engine can execute, so content fails fast on a typo. This layer is live for scripting: `drift-script` registers a Rhai-authored `Scripted` pricing strategy under a name, and a market can select it exactly like a built-in. Because the data model is fully data-addressable and versioned, further hooks (trader AI, event rules) and a determinism-hardened `wasmi` swap-in plug into the same layer with no schema or caller changes.

## The determinism firewall

The real-time flight layer never mutates the simulation directly. It reads sim state to render, and reports what happened in the cockpit — a kill, a death, a trade, a jump — as validated `Command`s applied at a tick boundary. The abstract galaxy simulation therefore stays deterministic and byte-identical for a fixed seed, and the flight layer is a pure edge subsystem. Sim types never leak into the renderer, and engine types never leak into the sim crates. The tested, engine-agnostic `flight` (kinematics) and `combat` (shield/hull) models carry the verifiable logic; the Bevy app is a thin driver over them.

## Usage

```sh
make test                 # full workspace test suite (must stay green)
make validate             # load + link the bundled mods, report errors
make run                  # run the equilibrium scenario (override: make run TICKS=5000 SEED=7)
make generate SYSTEMS=128 # generate a galaxy from a seed, as RON content

# Fly and fight in 3-D (Bevy; behind the `gui` feature). Oolite-style controls:
# arrows roll/pitch, ,/. yaw, W/S throttle, J torus-drive, I injectors, A fire,
# Tab cycle weapon, T target-lock, M missile, E ECM, Space dock (thread the slot),
# O market/outfitter, 1-9 jump. Docking saves your career; DRIFT_SAVE picks the
# file. Use the lawless frontier scenario for immediate pirate contact:
make play SCENARIO=scenarios/frontier.ron

# If that reports "Unable to find a GPU" when you know you have one: a debug build
# of wgpu requests the Vulkan validation layer, and if the loader cannot load it,
# instance creation fails outright. `make play` sets WGPU_VALIDATION=0 and
# WGPU_DEBUG=0 for you; running the binary directly does not, so pass them
# yourself.

# Play the living galaxy as a trader (interactive text): buy low, run cargo through
# pirate space, fight or flee, sell high, take loans/contracts. Try the lawless
# `frontier` scenario for real danger:
cargo run -p drift-cli -- play --mods mods/ --scenario scenarios/frontier.ron

# Watch the living galaxy in a window (egui/eframe): systems coloured by danger,
# jump edges, ships animated along their routes, pause/speed controls, piracy HUD,
# a live colour-coded event log, and a Pilot panel to fly it yourself:
cargo run -p drift-client -- --scenario scenarios/frontier.ron

# Server-authoritative multiplayer: run the host, then connect observers/players.
# The client must load the same mods as the server.
cargo run -p drift-server -- --scenario scenarios/frontier.ron --addr 127.0.0.1:4000
cargo run -p drift-client -- --connect 127.0.0.1:4000

# Watch prices converge:
cargo run -p drift-cli -- inspect --mods mods/ --scenario scenarios/equilibrium.ron --ticks 2000 --every 200

# Deterministic state dump (identical for a fixed seed):
cargo run -p drift-cli -- run --mods mods/ --scenario scenarios/equilibrium.ron --seed 42 --dump state.json

# Print the simulation event log (ambushes, bounties, navy battles, respawns).
# --log prints the recent tail at the end; --log-stream streams the full log live,
# tick by tick, to stdout (pipeable: ... --log-stream | grep Piracy):
cargo run -p drift-cli -- run --mods mods/ --scenario scenarios/frontier.ron --ticks 400 --log
cargo run -p drift-cli -- run --mods mods/ --scenario scenarios/frontier.ron --log-stream

# Stage a standalone combat encounter (squadron vs squadron):
cargo run -p drift-cli -- battle --mods mods/ --ship core:python --vs core:cobra_mk3 --per-side 3 --seed 1
```

## Content and formats

Mods live under `mods/<id>/` with a `manifest.toml` and RON content in `commodities/`, `production/`, `systems/`, `ships/`, `equipment/`, `ai/`, `models/`. Human-authored content uses RON; machine state dumps use JSON (which supports the RNG's 128-bit counter). Two scenarios ship: `equilibrium` (law-enforced, with navy and escorts) and `frontier` (lawless hard mode: heavy piracy, no navy or escorts).

## Roadmap (not yet built)

The next horizon is **M4: real-time multiplayer flight** — client prediction/rollback so several piloted ships share one authoritative server, which the current in-process flight layer does not yet do. Other planned work: more scripting hooks (trader AI, event rules) on the same `.rhai` layer; a larger galaxy and further economy depth (trade frictions/tariffs, consumer income) on top of the endogenous-capacity model; and more Oolite systems in the flight layer (station equipment and repair, witchspace misjumps, shootable traders, richer hull meshes). See `TODO.md` and `docs/dev/` for the full picture.

## License

Copyright (C) 2026 Shakeeb Alireza. Licensed under the GNU General Public License v3.0 or later; see `LICENSE`.
