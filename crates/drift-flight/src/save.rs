//! Persistence — save at the station, resume where you left off.
//!
//! Elite saved when you docked, and that single fact is what made everything else
//! matter: a ladder you climbed stayed climbed. Without it no progression mechanic
//! can exist even in principle, because every run starts from the same credits in
//! the same system with the same equipment (REVIEW.md 3.1).
//!
//! A save is two halves. The **galaxy** is [`drift_economy::WorldState`] — the
//! simulation's own round-trippable state, which knows nothing about a cockpit.
//! The **pilot** is [`Pilot`]: the cockpit state the flight layer owns and the sim
//! has never heard of (fuel in the tank, missiles in the rack, the bounty on your
//! head, what you have killed). Fitted *equipment* is deliberately not here — it
//! is bought with money, so it lives on the trader in the world state and comes
//! back with the galaxy.
//!
//! Like [`crate::nav`] and [`crate::targeting`], the rules live here, engine-free
//! and unit-tested; the Bevy app only calls them.
//!
//! **A save is bound to the content it was made against.** It stores the
//! `Registry::content_hash` fingerprint, the scenario path and the seed, and
//! [`SaveGame::check`] refuses a mismatch rather than restoring a galaxy of
//! twelve systems into a galaxy of eight. That is the same fingerprint the
//! client/server handshake uses, so a mod that changes behaviour invalidates a
//! save exactly when it would desync a network session.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use drift_economy::WorldState;

/// The save format's version. Bumped whenever [`SaveGame`] or [`Pilot`] changes
/// shape; an older file is refused rather than silently misread.
pub const SAVE_VERSION: u32 = 1;

/// Where the save lives when the player has not said otherwise. Overridden by the
/// `DRIFT_SAVE` environment variable — handy for keeping separate careers, and
/// for tests that must not touch a real one.
pub const DEFAULT_SAVE_FILE: &str = "drift-save.json";

/// The cockpit half of a save: what the flight layer owns and the simulation does
/// not model.
///
/// Credits, cargo, contracts and legal *consequences* all live in the world state;
/// this is only what the cockpit is authoritative for.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Pilot {
    /// Which trader in the restored world is the player's (`TraderId.0`).
    pub trader: u64,
    /// Fuel in the tank, in light-year units (see [`crate::nav::MAX_FUEL`]).
    pub fuel: f32,
    /// Missiles in the rack.
    pub missiles: u32,
    /// The bounty on the player's head, which [`crate::nav::legal_status`] reads.
    pub bounty: u32,
    /// Index of the currently selected weapon.
    pub weapon: usize,
    /// Lifetime confirmed kills — the combat rating ladder counts these
    /// (REVIEW.md 3.3).
    pub kills: u32,
}

/// What a save was made against. Kept separate from the galaxy and the pilot so
/// [`SaveGame::check`] can be decided — and tested — without a world in hand.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SaveHeader {
    pub version: u32,
    /// `Registry::content_hash` of the mods this career was played against.
    pub content_hash: u64,
    /// The scenario path the career was started with.
    pub scenario: String,
    /// The seed the world was built with. Restoring uses this, not a fresh one,
    /// so the galaxy's own RNG stream continues rather than restarting.
    pub seed: u64,
}

/// A complete save: the fingerprint of the content it was made against, the
/// galaxy, and the pilot.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SaveGame {
    #[serde(flatten)]
    pub header: SaveHeader,
    pub world: WorldState,
    pub pilot: Pilot,
}

/// Why a save on disk cannot be used for this run.
///
/// Every variant is *recoverable*: the caller starts a new career instead. A save
/// is never a reason to refuse to launch the game.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SaveMismatch {
    /// Written by a different version of the format.
    Version { found: u32, expected: u32 },
    /// Made against different content (a mod was added, changed, or removed).
    Content,
    /// Made against a different scenario.
    Scenario { found: String, expected: String },
}

impl std::fmt::Display for SaveMismatch {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SaveMismatch::Version { found, expected } => {
                write!(f, "save is format v{found}, this build reads v{expected}")
            }
            SaveMismatch::Content => {
                write!(f, "save was made against different mod content")
            }
            SaveMismatch::Scenario { found, expected } => {
                write!(f, "save is for scenario '{found}', this run is '{expected}'")
            }
        }
    }
}

impl SaveHeader {
    /// Whether a save with this header belongs to the run about to start.
    ///
    /// Checked *before* the state reaches the world, so a stale save is a message
    /// and a fresh career rather than a panic or a corrupted galaxy.
    pub fn check(&self, content_hash: u64, scenario: &str) -> Result<(), SaveMismatch> {
        if self.version != SAVE_VERSION {
            return Err(SaveMismatch::Version {
                found: self.version,
                expected: SAVE_VERSION,
            });
        }
        if self.content_hash != content_hash {
            return Err(SaveMismatch::Content);
        }
        if self.scenario != scenario {
            return Err(SaveMismatch::Scenario {
                found: self.scenario.clone(),
                expected: scenario.to_string(),
            });
        }
        Ok(())
    }
}

impl SaveGame {
    /// Convenience: [`SaveHeader::check`] on this save's header.
    pub fn check(&self, content_hash: u64, scenario: &str) -> Result<(), SaveMismatch> {
        self.header.check(content_hash, scenario)
    }
}

/// The save file for this run: `$DRIFT_SAVE` if set, else [`DEFAULT_SAVE_FILE`]
/// in the working directory.
pub fn save_path() -> PathBuf {
    std::env::var_os("DRIFT_SAVE")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(DEFAULT_SAVE_FILE))
}

/// Write a save to `path`, atomically.
///
/// The encode goes to a temporary file that is then renamed over the target, so a
/// crash mid-write leaves the previous save intact instead of a truncated one.
/// Docking is the only moment this is called, and losing a career to a bad write
/// at exactly that moment would be the worst possible bug in a progression game.
pub fn write(path: &Path, save: &SaveGame) -> std::io::Result<()> {
    let json = serde_json::to_vec_pretty(save)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, json)?;
    std::fs::rename(&tmp, path)
}

/// Read a save from `path`. `Ok(None)` means "no save here" — a first run, not an
/// error. A file that exists but does not parse *is* an error, so a corrupt save
/// is reported rather than silently ignored.
pub fn read(path: &Path) -> std::io::Result<Option<SaveGame>> {
    let bytes = match std::fs::read(path) {
        Ok(b) => b,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    };
    serde_json::from_slice(&bytes)
        .map(Some)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pilot() -> Pilot {
        Pilot {
            trader: 3,
            fuel: 4.25,
            missiles: 2,
            bounty: 12,
            weapon: 1,
            kills: 7,
        }
    }

    fn header(content_hash: u64, scenario: &str) -> SaveHeader {
        SaveHeader {
            version: SAVE_VERSION,
            content_hash,
            scenario: scenario.into(),
            seed: 42,
        }
    }

    #[test]
    fn a_save_from_the_same_content_and_scenario_is_accepted() {
        let h = header(0xdead_beef, "scenarios/equilibrium.ron");
        assert_eq!(h.check(0xdead_beef, "scenarios/equilibrium.ron"), Ok(()));
    }

    #[test]
    fn a_save_from_other_content_or_scenario_is_refused() {
        let h = header(1, "scenarios/equilibrium.ron");
        assert_eq!(
            h.check(2, "scenarios/equilibrium.ron"),
            Err(SaveMismatch::Content),
            "a mod change must invalidate the save, not corrupt the galaxy"
        );
        assert!(matches!(
            h.check(1, "scenarios/frontier.ron"),
            Err(SaveMismatch::Scenario { .. })
        ));
    }

    #[test]
    fn an_older_format_is_refused_by_version() {
        let mut h = header(1, "s");
        h.version = SAVE_VERSION - 1;
        assert!(matches!(h.check(1, "s"), Err(SaveMismatch::Version { .. })));
    }

    #[test]
    fn a_pilot_round_trips_through_the_file_format() {
        // The cockpit half is what the sim does not model, so nothing else checks
        // it: if a field is dropped here the player silently loses their kit.
        let json = serde_json::to_string(&pilot()).unwrap();
        let back: Pilot = serde_json::from_str(&json).unwrap();
        assert_eq!(back, pilot());
    }

    #[test]
    fn a_missing_file_is_a_first_run_and_a_corrupt_one_is_an_error() {
        let dir = std::env::temp_dir().join("drift-save-test");
        std::fs::create_dir_all(&dir).unwrap();
        let missing = dir.join("no-such-save.json");
        let _ = std::fs::remove_file(&missing);
        assert!(read(&missing).unwrap().is_none(), "no save is not an error");

        let corrupt = dir.join("corrupt.json");
        std::fs::write(&corrupt, b"{ not json").unwrap();
        assert!(read(&corrupt).is_err(), "a corrupt save is reported, not ignored");
        let _ = std::fs::remove_file(&corrupt);
    }
}
