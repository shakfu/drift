.PHONY: test run play client observe server validate inspect fmt lint check check-gui lint-gui build clean

# CLAUDE.md hard requirement: `make test` runs the full suite.
#
# The Bevy flight client is gated behind the `gui` feature and its binary declares
# `required-features = ["gui"]`, so a plain `--workspace` build skips the entire
# game and reports success. `check-gui` is therefore a prerequisite of `test`:
# without it the largest single source file in the repository has no compile
# coverage at all. See REVIEW.md section 6.1.
test: check-gui
	cargo test --workspace

build:
	cargo build --workspace

check: check-gui
	cargo check --workspace --all-targets

# Compile the feature-gated Bevy client (the game itself). Needs the Bevy Linux
# system deps: libudev-dev, libasound2-dev, libwayland-dev, libxkbcommon-dev, libx11-dev.
check-gui:
	cargo check -p drift-flight --features gui --all-targets

lint-gui:
	cargo clippy -p drift-flight --features gui --all-targets -- -D warnings

# Shared content/scenario inputs. Override on any target, e.g.:
#   make play SCENARIO=scenarios/frontier.ron
MODS ?= mods/
SCENARIO ?= scenarios/equilibrium.ron
SEED ?= 42
ADDR ?= 127.0.0.1:4000

# Load + link the bundled mods, report errors.
validate:
	cargo run -p drift-cli -- validate --mods $(MODS)

# Run the headless economy simulation.
# Override defaults, e.g.: make run TICKS=5000 SEED=7
TICKS ?= 2000
run:
	cargo run -p drift-cli -- run --mods $(MODS) --scenario $(SCENARIO) --ticks $(TICKS) --seed $(SEED)

# Play the real-time flight game (Bevy). Fly your trader in from the witchpoint to
# the station: arrows roll/pitch, ,/. yaw, W/S throttle, X stop, J torus drive,
# A fire, T lock, Tab weapon, M missile, E ECM, Space dock, 1-9 jump.
# Requires the `gui` feature.
play:
	cargo run -p drift-flight --features gui -- $(SCENARIO) $(MODS)

# Graphical observer of the living galaxy (egui/eframe), simulating in-process.
client:
	cargo run -p drift-client -- --mods $(MODS) --scenario $(SCENARIO) --seed $(SEED)

# Graphical observer attached to a running server instead of simulating locally.
# Point it at a host with: make observe ADDR=127.0.0.1:4000
observe:
	cargo run -p drift-client -- --mods $(MODS) --connect $(ADDR)

# Host an authoritative galaxy for networked clients to observe.
server:
	cargo run -p drift-server -- --mods $(MODS) --scenario $(SCENARIO) --seed $(SEED) --addr $(ADDR)

fmt:
	cargo fmt --all

lint: lint-gui
	cargo clippy --workspace --all-targets -- -D warnings

clean:
	cargo clean
