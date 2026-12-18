//! Every hyperspace edge in the bundled galaxy must be reachable on a full tank.
//! A longer edge shows on the jump list but can never be taken.

use std::path::PathBuf;

use drift_flight::nav::{can_jump, jump_distance, MAX_FUEL};
use drift_sim::load_registry;

#[test]
fn every_bundled_edge_fits_a_full_tank() {
    let mods = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../mods");
    let reg = load_registry(&mods).expect("core mods link");
    for sys in reg.systems() {
        for &dest in &sys.connections {
            let d = jump_distance(sys.position, reg.system(dest).position);
            assert!(
                can_jump(MAX_FUEL, d),
                "{} -> {} is {d:.1}, beyond a full tank",
                sys.name,
                reg.system(dest).name
            );
        }
    }
}
