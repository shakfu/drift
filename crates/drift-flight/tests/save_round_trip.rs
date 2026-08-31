//! End-to-end: a career saved to disk and read back into a fresh session.
//!
//! The unit tests in `drift_flight::save` cover the header rules and the file
//! I/O; `drift_sim`'s cover the world state's fidelity. What neither covers is the
//! thing the player actually cares about — that closing the game and opening it
//! again gives you back the ship you were flying, with the kit you paid for and
//! the money you had left.

use std::path::PathBuf;

use drift_economy::{Command, PlayerId};
use drift_flight::save::{self, Pilot, SaveGame, SaveHeader, SaveMismatch, SAVE_VERSION};
use drift_sim::{load_registry, load_scenario, Session};
use tempfile::TempDir;

const PLAYER: PlayerId = PlayerId(0);

fn repo(rel: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..").join(rel)
}

/// A session on the bundled content. The player is placed at Xexedi (tech level
/// 8), so the outfitter there stocks the top of the ladder.
fn session() -> Session {
    let registry = load_registry(&repo("mods")).expect("core mods link");
    let scenario = load_scenario(&repo("scenarios/equilibrium.ron")).expect("scenario parses");
    Session::new(registry, &scenario, 42).expect("session builds")
}

#[test]
fn a_career_survives_a_save_and_a_relaunch() {
    let mut original = session();
    let (ship, at, beam) = {
        let reg = original.registry();
        (
            reg.ship_id("core:cobra_mk3").unwrap(),
            reg.system_id("core:xexedi").unwrap(),
            reg.equipment_id("core:beam_laser").unwrap(),
        )
    };
    original.queue_command(Command::Spawn { player: PLAYER, ship, at, capital: 20_000 });
    original.world_mut().tick();
    let trader = original.world().traders().iter().find(|t| t.is_player()).unwrap().id;

    // Fly a while, then buy something expensive: the ladder is the thing that has
    // to survive.
    original.run(120);
    original.queue_command(Command::BuyEquipment { player: PLAYER, trader, equipment: beam });
    original.world_mut().tick();
    let expected_capital =
        original.world().traders().iter().find(|t| t.id == trader).unwrap().capital;
    let expected_tick = original.world().tick_count();
    assert!(
        original.world().traders().iter().find(|t| t.id == trader).unwrap().has(beam),
        "the laser is fitted before the save"
    );

    // Save exactly as docking does.
    let dir = TempDir::new().unwrap();
    let path = dir.path().join("career.json");
    let header = SaveHeader {
        version: SAVE_VERSION,
        content_hash: original.registry().content_hash(),
        scenario: "scenarios/equilibrium.ron".into(),
        seed: 42,
    };
    save::write(
        &path,
        &SaveGame {
            header,
            world: original.save_state(),
            pilot: Pilot {
                trader: trader.0,
                fuel: 3.5,
                missiles: 2,
                bounty: 18,
                weapon: 3,
                kills: 41,
            },
        },
    )
    .expect("the save writes");

    // Relaunch.
    let loaded = save::read(&path).expect("the save reads").expect("a save is there");
    let mut resumed = session();
    loaded
        .check(resumed.registry().content_hash(), "scenarios/equilibrium.ron")
        .expect("the save belongs to this run");
    let pilot = loaded.pilot.clone();
    resumed.load_state(loaded.world).expect("the galaxy restores");

    // The galaxy.
    assert_eq!(resumed.world().tick_count(), expected_tick, "time did not restart");
    let back = resumed
        .world()
        .traders()
        .iter()
        .find(|t| t.id.0 == pilot.trader)
        .expect("the player's own trader is still there");
    assert!(back.has(beam), "the kit that was paid for came back");
    assert_eq!(back.capital, expected_capital, "so did the money");

    // The cockpit.
    assert_eq!(pilot.fuel, 3.5);
    assert_eq!(pilot.missiles, 2);
    assert_eq!(pilot.bounty, 18);
    assert_eq!(pilot.weapon, 3);
    assert_eq!(pilot.kills, 41, "the rating ladder is not reset by a relaunch");
}

#[test]
fn a_save_made_against_other_content_is_refused_rather_than_loaded() {
    // The failure this prevents is silent: a save whose ids were interned against
    // different content restores a galaxy where every handle means something else.
    let s = session();
    let header = SaveHeader {
        version: SAVE_VERSION,
        content_hash: s.registry().content_hash().wrapping_add(1),
        scenario: "scenarios/equilibrium.ron".into(),
        seed: 42,
    };
    assert_eq!(
        header.check(s.registry().content_hash(), "scenarios/equilibrium.ron"),
        Err(SaveMismatch::Content)
    );
}
