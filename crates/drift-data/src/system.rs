//! Star system schema — a node in the galaxy graph and a marketplace.

use serde::{Deserialize, Serialize};

use crate::commodity::CommodityAmount;

/// A star system: a market, a set of industries, and jump connections to other
/// systems.
///
/// `initial_stock` does double duty: it is both the market's starting inventory
/// *and* its equilibrium anchor. Pricing reads the anchor to decide whether the
/// current stock is a surplus (cheap) or a shortage (dear), so authoring a
/// system's "normal" stock levels is how you tune its baseline economy.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SystemDef {
    /// Namespaced unique id.
    pub id: String,
    /// Human-readable name.
    pub name: String,
    /// 2-D galactic coordinates; jump distance is Euclidean over these.
    pub position: [f64; 2],
    /// Recipe ids this system runs each tick (its industries).
    pub industries: Vec<String>,
    /// System ids reachable by a single jump. Expected to be symmetric; the
    /// loader warns if a connection is not mirrored.
    pub connections: Vec<String>,
    /// Starting inventory and equilibrium anchor for each commodity.
    pub initial_stock: Vec<CommodityAmount>,
    /// Name of the pricing strategy this market uses (resolved via the plugin
    /// seam, e.g. `"supply_demand_v1"`).
    pub pricing: String,
    /// Lawlessness of routes into this system, in `[0, 1]`. Scales the chance a
    /// laden trader travelling here is ambushed by pirates. `0` (the default) is
    /// perfectly safe.
    #[serde(default)]
    pub danger: f64,
    /// How industrially advanced the system is, on Elite's 0-15 scale.
    ///
    /// This is what an equipment ladder gates against: the outfitter here stocks
    /// only items at or below this level, so a beam laser is a reason to fly
    /// somewhere rather than a line item you can buy anywhere with the cash
    /// (REVIEW.md 3.2 and 3.6). Defaults to [`DEFAULT_TECH_LEVEL`] — a middling
    /// world — so existing content keeps loading and simply stocks the basics.
    #[serde(default = "default_tech_level")]
    pub tech_level: u8,
    /// How strictly the system is policed, on Elite's 0-7 scale: 0 is Anarchy
    /// (nobody scans, nobody cares) and 7 is a Corporate State (scanned on the
    /// way in). Contraband smuggling is the trade this dial governs — a cargo of
    /// narcotics is worth most exactly where it is most likely to be found
    /// (REVIEW.md 3.5). Defaults to [`DEFAULT_GOVERNMENT`].
    #[serde(default = "default_government")]
    pub government: u8,
    /// One line of flavour, the last third of Elite's three-token legibility:
    /// economy, government, tech level, and a sentence that made the place a
    /// place. Empty by default.
    #[serde(default)]
    pub description: String,
}

/// The government a system gets when its content does not say: middling, so the
/// law exists but is not oppressive.
pub const DEFAULT_GOVERNMENT: u8 = 4;

fn default_government() -> u8 {
    DEFAULT_GOVERNMENT
}

/// The tech level a system gets when its content does not say. Middling: enough
/// for the cheap essentials, not enough for the ladder's top rungs.
pub const DEFAULT_TECH_LEVEL: u8 = 5;

fn default_tech_level() -> u8 {
    DEFAULT_TECH_LEVEL
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn system_ron_roundtrips() {
        let def = SystemDef {
            id: "core:lave".into(),
            name: "Lave".into(),
            position: [0.0, 0.0],
            industries: vec!["core:agriculture".into()],
            connections: vec!["core:diso".into()],
            initial_stock: vec![CommodityAmount {
                commodity: "core:food".into(),
                qty: 500,
            }],
            pricing: "supply_demand_v1".into(),
            danger: 0.3,
            tech_level: 7,
            government: 5,
            description: "A green and pleasant world.".into(),
        };
        let text = ron::to_string(&def).unwrap();
        let back: SystemDef = ron::from_str(&text).unwrap();
        assert_eq!(def, back);
    }

    #[test]
    fn danger_defaults_to_zero() {
        let text = r#"(id: "s", name: "S", position: (0.0, 0.0), industries: [], connections: [], initial_stock: [], pricing: "supply_demand_v1")"#;
        let s: SystemDef = ron::from_str(text).unwrap();
        assert_eq!(s.danger, 0.0);
    }
}
