//! Procedural galaxy generation — scale from a seed.
//!
//! Elite generated 2,048 systems per galaxy from a seed, and that scale was the
//! discovery: the map was bigger than any one career. Drift ships eight
//! hand-authored systems (REVIEW.md 3.7). It already has the machinery — a seeded
//! `DetRng`, and a link-time validator that will reject anything malformed — so
//! what was missing was a generator.
//!
//! **The constraint that makes this non-trivial.** Elite's economy was decorative:
//! a lookup table and a random fluctuation, so any system could sit anywhere.
//! Drift's is a real production chain, and NPC traders move goods *one jump at a
//! time*. A mining world whose ore has no smelter within one jump is not a
//! flavourful backwater — it is a dead market whose price integrates to the clamp.
//! So the generator's job is not "scatter systems"; it is **place roles so that
//! every produced good has a consumer next door**, and then prove it
//! ([`check_chain`], which the tests run over hundreds of seeds).
//!
//! Output is [`SystemDef`]s, i.e. ordinary content. The generator writes RON that
//! goes through the same loader and the same validation as a hand-authored mod —
//! it is a content *author*, not a second pipeline.

use std::collections::{HashMap, HashSet};

use drift_core::DetRng;
use drift_data::{CommodityAmount, SystemDef};

/// A system's economic role: which recipes it runs, and therefore what it puts
/// into the market and what it takes out.
///
/// These are the bundled `core` chain's roles. A generator for other content
/// would name that content's recipes; the *shape* — produces, consumes, needs a
/// neighbour — is what generalises.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    /// Grows food, eats machinery.
    Agricultural,
    /// Digs ore, eats food.
    Mining,
    /// Smelts ore into alloys, eats food.
    Refinery,
    /// Fabricates machinery from alloys.
    Industrial,
    /// Turns machinery and food into luxuries.
    Manufacturing,
    /// Produces nothing; sinks machinery and luxuries.
    Consumer,
}

/// What a recipe puts on the market and what it takes off it, mirroring
/// `mods/core/production/recipes.ron`.
///
/// One table, read in both directions. Deriving [`Role::produces`] from *roles*
/// instead would be ambiguous the moment two roles share a recipe — `use_machinery`
/// belongs to both the agricultural world and the rich consumer — and a reverse
/// lookup that picks the first match silently attributes the wrong goods to a
/// system. Recipes are the thing that is actually unambiguous.
pub fn recipe_io(recipe: &str) -> Option<(&'static [&'static str], &'static [&'static str])> {
    // (produces, consumes)
    Some(match recipe {
        "core:farming" => (&["core:food"], &[] as &[&str]),
        "core:mining" => (&["core:ore"], &[]),
        "core:smelting" => (&["core:alloys"], &["core:ore"]),
        "core:fabrication" => (&["core:machinery"], &["core:alloys"]),
        "core:luxury_manufacture" => (&["core:luxuries"], &["core:machinery", "core:food"]),
        "core:eat_food" => (&[], &["core:food"]),
        "core:use_machinery" => (&[], &["core:machinery"]),
        "core:consume_luxuries" => (&[], &["core:luxuries"]),
        _ => return None,
    })
}

/// Everything a set of industries produces, then everything it consumes, each
/// without duplicates and in a stable order.
fn goods_of(industries: &[&str]) -> (Vec<&'static str>, Vec<&'static str>) {
    let mut produces: Vec<&'static str> = Vec::new();
    let mut consumes: Vec<&'static str> = Vec::new();
    for r in industries {
        if let Some((p, c)) = recipe_io(r) {
            for g in p {
                if !produces.contains(g) {
                    produces.push(g);
                }
            }
            for g in c {
                if !consumes.contains(g) {
                    consumes.push(g);
                }
            }
        }
    }
    (produces, consumes)
}

impl Role {
    /// Every role, in chain order — which is also the order a BFS assigns them,
    /// so neighbours end up complementary.
    pub const ALL: [Role; 6] = [
        Role::Agricultural,
        Role::Mining,
        Role::Refinery,
        Role::Industrial,
        Role::Manufacturing,
        Role::Consumer,
    ];

    /// The recipe ids this role runs.
    pub fn industries(self) -> &'static [&'static str] {
        match self {
            Role::Agricultural => &["core:farming", "core:use_machinery"],
            Role::Mining => &["core:mining", "core:eat_food"],
            Role::Refinery => &["core:smelting", "core:eat_food"],
            Role::Industrial => &["core:fabrication"],
            Role::Manufacturing => &["core:luxury_manufacture"],
            Role::Consumer => &["core:use_machinery", "core:consume_luxuries"],
        }
    }

    /// The goods this role puts on the market, from its recipes.
    pub fn produces(self) -> Vec<&'static str> {
        goods_of(self.industries()).0
    }

    /// The goods this role takes off the market, as industrial input or as
    /// population demand.
    pub fn consumes(self) -> Vec<&'static str> {
        goods_of(self.industries()).1
    }

    /// Every good this system's market carries: what it makes plus what it buys.
    /// A system trades exactly these (see the header of `mods/core/systems`), and
    /// running an industry on a good the market does not carry is a hard
    /// `World::new` error.
    fn goods(self) -> Vec<&'static str> {
        let (produces, consumes) = goods_of(self.industries());
        let mut out = produces;
        for c in consumes {
            if !out.contains(&c) {
                out.push(c);
            }
        }
        out
    }

    /// Stock for a good: a producer holds a surplus, a consumer a working stock.
    /// This doubles as the market's equilibrium anchor, so it is what "normal"
    /// means for this system.
    fn stock(self, good: &str) -> u32 {
        if self.produces().contains(&good) {
            300
        } else {
            200
        }
    }
}

/// What to generate.
#[derive(Debug, Clone)]
pub struct GalaxyParams {
    /// How many systems.
    pub count: usize,
    /// Seed. The same seed always produces the same galaxy.
    pub seed: u64,
    /// Id namespace for the generated systems (e.g. `"gen"` gives `"gen:xeer"`).
    pub namespace: String,
    /// How many nearest neighbours each system links to before the graph is
    /// repaired for connectivity and for the production chain.
    pub links: usize,
    /// Pricing strategy name every generated system uses.
    pub pricing: String,
}

impl Default for GalaxyParams {
    fn default() -> Self {
        Self {
            count: 64,
            seed: 1,
            namespace: "gen".into(),
            links: 3,
            pricing: "supply_demand_v1".into(),
        }
    }
}

/// Generate a galaxy.
///
/// Deterministic in `params.seed`: same seed, same galaxy, byte for byte.
pub fn generate(params: &GalaxyParams) -> Vec<SystemDef> {
    let n = params.count.max(Role::ALL.len());
    let mut rng = DetRng::from_seed(params.seed);

    // 1. Scatter systems over a plane, sized so density stays roughly constant as
    //    the count grows (jump distances mean the same thing in a big galaxy).
    let extent = (n as f64).sqrt() * 9.0;
    let positions: Vec<[f64; 2]> = (0..n)
        .map(|_| {
            [
                rng.unit_f64() * extent - extent / 2.0,
                rng.unit_f64() * extent - extent / 2.0,
            ]
        })
        .collect();

    // 2. Link each system to its nearest neighbours, symmetrically.
    let mut edges: Vec<HashSet<usize>> = vec![HashSet::new(); n];
    for i in 0..n {
        let mut by_distance: Vec<(usize, f64)> = (0..n)
            .filter(|j| *j != i)
            .map(|j| (j, distance(positions[i], positions[j])))
            .collect();
        by_distance.sort_by(|a, b| a.1.total_cmp(&b.1).then(a.0.cmp(&b.0)));
        for (j, _) in by_distance.into_iter().take(params.links) {
            edges[i].insert(j);
            edges[j].insert(i);
        }
    }

    // 3. A galaxy with an unreachable island is a galaxy with content nobody can
    //    visit, so stitch components together by their closest pair.
    connect_components(&positions, &mut edges);

    // 4. Assign roles by breadth-first walk, stepping along the production chain,
    //    so a producer's neighbours are the things that consume what it makes.
    let roles = assign_roles(n, &edges);

    // 5. Repair: anything the walk left stranded gets a direct link to the nearest
    //    system that can take its output. This is what turns "usually fine" into
    //    an invariant.
    repair_chain(&positions, &mut edges, &roles);

    let names = unique_names(n, &mut rng);
    (0..n)
        .map(|i| {
            let role = roles[i];
            let mut connections: Vec<usize> = edges[i].iter().copied().collect();
            connections.sort_unstable();
            SystemDef {
                id: format!("{}:{}", params.namespace, names[i].to_lowercase()),
                name: names[i].clone(),
                position: positions[i],
                industries: role.industries().iter().map(|s| s.to_string()).collect(),
                connections: connections
                    .iter()
                    .map(|j| format!("{}:{}", params.namespace, names[*j].to_lowercase()))
                    .collect(),
                initial_stock: {
                    let mut stock: Vec<CommodityAmount> = role
                        .goods()
                        .iter()
                        .map(|g| CommodityAmount { commodity: g.to_string(), qty: role.stock(g) })
                        .collect();
                    // The lawless worlds trade contraband, which is what gives the
                    // smuggling axis somewhere to start and finish. No industry
                    // makes it: it simply exists where the law does not reach.
                    if government_at(positions[i], extent) <= CONTRABAND_GOVERNMENT {
                        for good in CONTRABAND {
                            stock.push(CommodityAmount { commodity: good.to_string(), qty: 120 });
                        }
                    }
                    stock
                },
                pricing: params.pricing.clone(),
                // Lawless places are the ones far from the middle of the map: the
                // frontier is literally the frontier.
                danger: (frontier(positions[i], extent) * 0.5 * 100.0).round() / 100.0,
                // And the frontier is poor and loosely governed, which puts the
                // good equipment in the settled core and the contraband outside it.
                tech_level: (9.0 - frontier(positions[i], extent) * 7.0).round() as u8,
                government: government_at(positions[i], extent),
                description: describe(role),
            }
        })
        .collect()
}

/// The contraband goods a lawless world trades, and the government at or below
/// which it trades them. Matches `mods/core/commodities`: a good is contraband
/// because its `illegal` flag says so, and it is *sold* where nobody is checking.
const CONTRABAND: [&str; 2] = ["core:narcotics", "core:firearms"];
const CONTRABAND_GOVERNMENT: u8 = 2;

/// How strictly a system is policed, from where it sits: the settled core is
/// well-governed and the frontier is not.
fn government_at(p: [f64; 2], extent: f64) -> u8 {
    (7.0 - frontier(p, extent) * 6.0).round() as u8
}

/// A system's distance from the galactic centre, normalised to `[0, 1]`.
fn frontier(p: [f64; 2], extent: f64) -> f64 {
    let r = (p[0] * p[0] + p[1] * p[1]).sqrt();
    (r / (extent / 2.0)).clamp(0.0, 1.0)
}

fn distance(a: [f64; 2], b: [f64; 2]) -> f64 {
    let (dx, dy) = (a[0] - b[0], a[1] - b[1]);
    (dx * dx + dy * dy).sqrt()
}

/// Join disconnected components by their closest pair of systems, until one
/// component remains.
fn connect_components(positions: &[[f64; 2]], edges: &mut [HashSet<usize>]) {
    loop {
        let comp = components(edges);
        let count = comp.iter().copied().max().map_or(0, |m| m + 1);
        if count <= 1 {
            return;
        }
        // Closest pair spanning two different components.
        let mut best: Option<(usize, usize, f64)> = None;
        for i in 0..positions.len() {
            for j in (i + 1)..positions.len() {
                if comp[i] == comp[j] {
                    continue;
                }
                let d = distance(positions[i], positions[j]);
                if best.is_none_or(|(_, _, bd)| d < bd) {
                    best = Some((i, j, d));
                }
            }
        }
        let Some((i, j, _)) = best else { return };
        edges[i].insert(j);
        edges[j].insert(i);
    }
}

/// Component id per system.
fn components(edges: &[HashSet<usize>]) -> Vec<usize> {
    let mut comp = vec![usize::MAX; edges.len()];
    let mut next = 0;
    for start in 0..edges.len() {
        if comp[start] != usize::MAX {
            continue;
        }
        let mut stack = vec![start];
        comp[start] = next;
        while let Some(v) = stack.pop() {
            for &w in &edges[v] {
                if comp[w] == usize::MAX {
                    comp[w] = next;
                    stack.push(w);
                }
            }
        }
        next += 1;
    }
    comp
}

/// Assign roles round-robin over a breadth-first walk of the graph.
///
/// Two properties matter, and only together:
///
/// - **Every role appears** (whenever there are at least as many systems as
///   roles), because the walk hands them out in rotation by *visit order*. An
///   earlier version stepped the chain by hop *distance*, which on a star-shaped
///   graph gave the hub one role and all five spokes another — a galaxy of miners
///   with nowhere to sell ore, that [`repair_chain`] then could not fix because
///   no smelter existed anywhere.
/// - **Neighbours tend to be complementary**, because a breadth-first order is
///   spatially coherent and consecutive roles are consecutive links in the
///   production chain.
///
/// "Tend to" is not an invariant, which is what [`repair_chain`] is for.
fn assign_roles(n: usize, edges: &[HashSet<usize>]) -> Vec<Role> {
    let mut roles = vec![None; n];
    let mut order = 0usize;
    let mut queue = std::collections::VecDeque::new();
    // Every start, so an unvisited system (impossible after `connect_components`,
    // but cheap to be safe about) still gets a role.
    for start in 0..n {
        if roles[start].is_some() {
            continue;
        }
        roles[start] = Some(order % Role::ALL.len());
        order += 1;
        queue.push_back(start);
        while let Some(v) = queue.pop_front() {
            // Neighbours in a stable order, so the walk is deterministic.
            let mut ns: Vec<usize> = edges[v].iter().copied().collect();
            ns.sort_unstable();
            for w in ns {
                if roles[w].is_none() {
                    roles[w] = Some(order % Role::ALL.len());
                    order += 1;
                    queue.push_back(w);
                }
            }
        }
    }
    roles.into_iter().map(|r| Role::ALL[r.expect("every system is visited")]).collect()
}

/// Give every producer a neighbour that consumes what it makes.
///
/// The BFS gets this right almost everywhere, but a system on the end of a chain
/// can be surrounded by the wrong roles. Rather than reshuffle the whole galaxy,
/// add one edge to the nearest system that can take the output: the map stays the
/// shape the positions describe, and the invariant holds.
fn repair_chain(positions: &[[f64; 2]], edges: &mut [HashSet<usize>], roles: &[Role]) {
    for i in 0..roles.len() {
        for good in roles[i].produces() {
            let served = edges[i].iter().any(|j| roles[*j].consumes().contains(&good));
            if served {
                continue;
            }
            let nearest = (0..roles.len())
                .filter(|j| *j != i && roles[*j].consumes().contains(&good))
                .min_by(|a, b| {
                    distance(positions[i], positions[*a])
                        .total_cmp(&distance(positions[i], positions[*b]))
                        .then(a.cmp(b))
                });
            if let Some(j) = nearest {
                edges[i].insert(j);
                edges[j].insert(i);
            }
        }
    }
}

/// Whether every produced good has a consumer one jump away.
///
/// The generator's contract, exposed so callers (and the tests) can assert it
/// rather than trust it. Returns the systems that fail, by index.
///
/// Reads the systems' own `industries`, through [`recipe_io`] — not through the
/// roles that produced them — so it is a genuine check of the output rather than a
/// restatement of the generator's intent.
pub fn check_chain(systems: &[SystemDef]) -> Vec<usize> {
    let index: HashMap<&str, usize> =
        systems.iter().enumerate().map(|(i, s)| (s.id.as_str(), i)).collect();
    fn industries(s: &SystemDef) -> Vec<&str> {
        s.industries.iter().map(String::as_str).collect()
    }

    let mut bad = Vec::new();
    for (i, s) in systems.iter().enumerate() {
        let (produced, _) = goods_of(&industries(s));
        for good in produced {
            let served = s.connections.iter().any(|c| {
                index.get(c.as_str()).is_some_and(|j| {
                    goods_of(&industries(&systems[*j])).1.contains(&good)
                })
            });
            if !served {
                bad.push(i);
                break;
            }
        }
    }
    bad
}

fn describe(role: Role) -> String {
    match role {
        Role::Agricultural => "Farmland to the horizon, and one spaceport.",
        Role::Mining => "A mining camp with delusions of a city.",
        Role::Refinery => "Smelters run day and night; the air tastes of iron.",
        Role::Industrial => "Fabrication yards, and the noise that comes with them.",
        Role::Manufacturing => "Where luxuries are made by people who cannot afford them.",
        Role::Consumer => "Rich, comfortable, and importing everything it touches.",
    }
    .to_string()
}

/// Elite-flavoured pronounceable names, from a seeded syllable table.
///
/// Uniqueness matters more than beauty here: a duplicate id is a hard load error,
/// so a collision falls back to a numeric suffix rather than to a retry loop that
/// might not terminate.
fn unique_names(n: usize, rng: &mut DetRng) -> Vec<String> {
    const HEAD: [&str; 16] = [
        "Ti", "Za", "Le", "Or", "Xe", "Re", "Di", "La", "Bi", "Qu", "Ve", "En", "Ma", "So", "Ar",
        "Ce",
    ];
    const MID: [&str; 12] = [
        "on", "ex", "an", "er", "us", "in", "ar", "ol", "ed", "is", "at", "or",
    ];
    const TAIL: [&str; 12] = [
        "sla", "ce", "te", "ri", "za", "di", "ve", "na", "ge", "ka", "mi", "ta",
    ];
    let mut used: HashSet<String> = HashSet::new();
    let mut out = Vec::with_capacity(n);
    for i in 0..n {
        let pick = |rng: &mut DetRng, table: &[&str]| -> String {
            table[(rng.next_u64() as usize) % table.len()].to_string()
        };
        let mut name = format!(
            "{}{}{}",
            pick(rng, &HEAD),
            if rng.unit_f64() < 0.55 { pick(rng, &MID) } else { String::new() },
            pick(rng, &TAIL)
        );
        if used.contains(&name) {
            // The syllable table is small, so collisions are certain at scale and
            // a duplicate id is a hard load error. Suffix until unique.
            let base = name.clone();
            let mut suffix = i;
            while used.contains(&name) {
                name = format!("{base}{suffix}");
                suffix += 1;
            }
        }
        used.insert(name.clone());
        out.push(name);
    }
    out
}

/// Render generated systems as a RON content file, ready to drop in a mod's
/// `systems/` directory.
pub fn to_ron(systems: &[SystemDef], seed: u64) -> String {
    let mut s = format!(
        "// Generated galaxy: {} systems from seed {seed}.\n\
         //\n\
         // Produced by `drift-cli generate`. Every producing system has a consumer\n\
         // of its output one jump away, because NPC traders move goods one jump at\n\
         // a time and a market with no reachable buyer is a dead one.\n[\n",
        systems.len()
    );
    for d in systems {
        s += &format!(
            "    (id: {:?}, name: {:?}, position: ({:?}, {:?}),\n     industries: [{}],\n     connections: [{}],\n     initial_stock: [{}],\n     pricing: {:?}, tech_level: {}, government: {}, danger: {:?},\n     description: {:?}),\n\n",
            d.id,
            d.name,
            d.position[0],
            d.position[1],
            d.industries.iter().map(|i| format!("{i:?}")).collect::<Vec<_>>().join(", "),
            d.connections.iter().map(|c| format!("{c:?}")).collect::<Vec<_>>().join(", "),
            d.initial_stock
                .iter()
                .map(|a| format!("(commodity: {:?}, qty: {})", a.commodity, a.qty))
                .collect::<Vec<_>>()
                .join(", "),
            d.pricing,
            d.tech_level,
            d.government,
            d.danger,
            d.description,
        );
    }
    s += "]\n";
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    fn galaxy(count: usize, seed: u64) -> Vec<SystemDef> {
        generate(&GalaxyParams { count, seed, ..GalaxyParams::default() })
    }

    #[test]
    fn generation_is_deterministic() {
        assert_eq!(galaxy(40, 7), galaxy(40, 7));
        assert_ne!(galaxy(40, 7), galaxy(40, 8), "a different seed is a different galaxy");
    }

    #[test]
    fn every_producer_has_a_buyer_one_jump_away() {
        // The invariant the whole generator exists for. Elite could scatter
        // systems freely because its economy was decorative; Drift's traders move
        // goods one jump at a time, so a producer with no neighbouring consumer is
        // a dead market whose price integrates to the clamp.
        for seed in 0..120 {
            let g = galaxy(48, seed);
            let bad = check_chain(&g);
            assert!(bad.is_empty(), "seed {seed}: stranded systems {bad:?}");
        }
    }

    #[test]
    fn the_invariant_holds_at_awkward_sizes() {
        // Small counts are where a chain-walk generator breaks: fewer systems than
        // roles, or exactly as many.
        for count in [1, 2, 5, 6, 7, 13] {
            for seed in 0..40 {
                let g = galaxy(count, seed);
                assert!(
                    check_chain(&g).is_empty(),
                    "count {count} seed {seed} stranded {:?}",
                    check_chain(&g)
                );
            }
        }
    }

    #[test]
    fn the_galaxy_is_one_connected_map() {
        // An unreachable island is content no career can visit.
        for seed in 0..40 {
            let g = galaxy(50, seed);
            let index: HashMap<&str, usize> =
                g.iter().enumerate().map(|(i, s)| (s.id.as_str(), i)).collect();
            let mut seen = HashSet::new();
            let mut stack = vec![0usize];
            seen.insert(0usize);
            while let Some(v) = stack.pop() {
                for c in &g[v].connections {
                    let j = index[c.as_str()];
                    if seen.insert(j) {
                        stack.push(j);
                    }
                }
            }
            assert_eq!(seen.len(), g.len(), "seed {seed}: galaxy is not connected");
        }
    }

    #[test]
    fn connections_are_symmetric_and_never_self_referential() {
        // The loader warns on a one-way jump; a self-link would be a jump to
        // nowhere.
        let g = galaxy(60, 3);
        let index: HashMap<&str, usize> =
            g.iter().enumerate().map(|(i, s)| (s.id.as_str(), i)).collect();
        for s in &g {
            for c in &s.connections {
                assert_ne!(c, &s.id, "{} links to itself", s.id);
                let j = index[c.as_str()];
                assert!(g[j].connections.contains(&s.id), "{} -> {} is one-way", s.id, c);
            }
        }
    }

    #[test]
    fn ids_are_unique() {
        // A duplicate id is a hard load error, and the name table is small enough
        // that collisions are certain at scale.
        let g = galaxy(400, 11);
        let ids: HashSet<&str> = g.iter().map(|s| s.id.as_str()).collect();
        assert_eq!(ids.len(), g.len(), "generated ids collided");
    }

    #[test]
    fn every_system_trades_what_its_industries_touch() {
        // A system that runs an industry on a good its market does not carry
        // fails `World::new` with `MissingIndustryCommodity`. Catch it here.
        for s in galaxy(80, 5) {
            let traded: HashSet<&str> =
                s.initial_stock.iter().map(|a| a.commodity.as_str()).collect();
            for recipe in &s.industries {
                let (produces, consumes) =
                    recipe_io(recipe).expect("generated recipes are known");
                for good in produces.iter().chain(consumes) {
                    assert!(
                        traded.contains(good),
                        "{} runs {recipe} on {good} but does not trade it",
                        s.id
                    );
                }
            }
        }
    }

    #[test]
    fn lawless_worlds_trade_contraband_and_policed_ones_do_not() {
        // The smuggling axis needs somewhere to buy and somewhere to sell, and it
        // has to be somewhere the law is thin — otherwise the risk is not a
        // choice, just a tax.
        let g = galaxy(200, 4);
        let mut lawless = 0;
        for s in &g {
            let trades = s.initial_stock.iter().any(|a| CONTRABAND.contains(&a.commodity.as_str()));
            if trades {
                lawless += 1;
                assert!(s.government <= CONTRABAND_GOVERNMENT, "{} is government {}", s.id, s.government);
            } else {
                assert!(s.government > CONTRABAND_GOVERNMENT);
            }
        }
        assert!(lawless > 0, "a galaxy with nowhere to buy contraband has no smuggling");
    }

    #[test]
    fn the_frontier_is_poorer_and_less_policed_than_the_core() {
        // The map should mean something: good equipment in the settled middle,
        // contraband and danger out at the edge.
        let g = galaxy(200, 2);
        let centre = |s: &SystemDef| (s.position[0].powi(2) + s.position[1].powi(2)).sqrt();
        let mut sorted: Vec<&SystemDef> = g.iter().collect();
        sorted.sort_by(|a, b| centre(a).total_cmp(&centre(b)));
        let inner = &sorted[..20];
        let outer = &sorted[sorted.len() - 20..];
        let mean = |v: &[&SystemDef], f: fn(&SystemDef) -> f64| {
            v.iter().map(|s| f(s)).sum::<f64>() / v.len() as f64
        };
        assert!(mean(inner, |s| s.tech_level as f64) > mean(outer, |s| s.tech_level as f64));
        assert!(mean(inner, |s| s.government as f64) > mean(outer, |s| s.government as f64));
        assert!(mean(inner, |s| s.danger) < mean(outer, |s| s.danger));
    }

    #[test]
    fn the_ron_output_parses_back_as_content() {
        // The generator is a content author, so its output has to be readable by
        // the same loader that reads hand-authored files.
        let g = galaxy(24, 9);
        let text = to_ron(&g, 9);
        let back: Vec<SystemDef> = ron::from_str(&text).expect("generated RON parses");
        assert_eq!(back, g, "the round trip loses nothing");
    }
}
