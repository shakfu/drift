//! Equipment schema — the outfitter's stock.
//!
//! Elite's compulsion loop was a *known price list*. Cargo bay, fuel scoop, ECM,
//! beam laser, energy unit, docking computer, galactic drive, military laser: each
//! one a number you were saving toward, and each one visibly widening where you
//! could survive. Drift had none of it — all four weapons, missiles and ECM were
//! on the ship at tick zero and docking refuelled and rearmed for free, so money
//! had almost nothing to buy (REVIEW.md 3.2).
//!
//! An [`EquipmentDef`] is content, like a commodity or a ship: a mod adds items by
//! dropping a `.ron` file in `equipment/`, with no engine change. What each item
//! *does* is an [`EquipmentKind`] — a closed enum, in the same spirit as
//! [`crate::HullShape`], because the flight layer has to actually implement each
//! effect. Adding a *new kind* of effect is an engine change; adding a new item,
//! price, or tech gate is not.
//!
//! [`tech_level`](EquipmentDef::tech_level) is what makes the ladder a journey
//! rather than a shopping list: a beam laser is only for sale at a system
//! industrial enough to build one, so the ratchet drives you outward.

use serde::{Deserialize, Serialize};

/// What a piece of equipment does once fitted.
///
/// Closed on purpose: every variant is a capability the flight client implements.
/// Content chooses items and prices; the engine owns behaviour.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EquipmentKind {
    /// Unlocks a weapon mount in the cockpit, by index into the client's weapon
    /// table. Mount 0 (the pulse laser) is fitted as standard and needs no item.
    Weapon { mount: u8 },
    /// A rack that lets the ship carry homing missiles, and how many.
    MissileRack { capacity: u32 },
    /// Electronic counter-measures: detonates incoming missiles.
    Ecm,
    /// Lets the ship scoop drifting cargo canisters. In Elite this was the item
    /// that turned a kill into a payday, which is exactly its job here.
    CargoScoop,
    /// Extra cargo capacity, in mass units, on top of the hull's own.
    CargoBay { extra: u32 },
    /// Fuel injectors: a fuel-burning combat boost, distinct from the (free)
    /// torus drive and usable while mass-locked.
    Injectors,
    /// Flies the ship into the station's slot for you — worth its price only
    /// because docking by hand is a skill test.
    DockingComputer,
}

/// A purchasable item and what it costs to fit.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EquipmentDef {
    /// Namespaced unique id (e.g. `"core:beam_laser"`).
    pub id: String,
    /// Human-readable name, shown in the outfitter.
    pub name: String,
    /// Price in credits.
    pub price: i64,
    /// The minimum system tech level that stocks this item. A system below it
    /// does not offer the item at all.
    pub tech_level: u8,
    /// What fitting it does.
    pub kind: EquipmentKind,
    /// One line of outfitter copy.
    #[serde(default)]
    pub description: String,
}
