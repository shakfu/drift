//! NPC AI schema: priority trees.
//!
//! A role is an ordered list of [`Priority`] entries, evaluated top to bottom
//! until one yields a [`Behaviour`]. The shape is ported from Oolite's
//! priority-AI library (`oolite-priorityai.js`, GPLv2-or-later, (c) Giles C
//! Williams and contributors): the trees are content; the primitives they name
//! are engine code. Primitives are closed enums, so a misspelled name fails at
//! parse time rather than in flight.

use serde::{Deserialize, Serialize};

/// A yes/no question about the ship's situation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Condition {
    /// Hull at or below the ship's nerve threshold.
    LosingCombat,
    /// An enemy is within engagement range.
    InCombat,
    /// A Fugitive is within engagement range.
    ScannerContainsFugitive,
    /// An Offender or Fugitive is within engagement range.
    ScannerContainsOffender,
    /// Something hit this ship recently and is still around.
    UnderAttack,
    /// The victim has jettisoned the cargo this pack demanded.
    CargoDemandsMet,
    /// A cargo canister is within engagement range.
    ScannerContainsSalvage,
}

/// A side effect that sets up what a behaviour acts on (e.g. its target).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Configuration {
    /// Target the nearest enemy.
    AcquireNearestEnemy,
    /// Target the nearest Fugitive in engagement range.
    AcquireFugitive,
    /// Target the nearest Offender or Fugitive in engagement range.
    AcquireOffender,
    /// Target whatever last hit this ship.
    AcquireAttacker,
    /// Target the nearest cargo canister in engagement range.
    AcquireSalvage,
}

/// What the ship does until it next reconsiders.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Behaviour {
    /// Coast; hold this stretch of space.
    Idle,
    /// Close on the current target, then circle it and fire.
    DestroyCurrentTarget,
    /// Run from the current target without firing.
    FleeCombat,
    /// Fly to the targeted canister and scoop it.
    CollectSalvage,
    /// Fly into the station's docking slot and leave the scene.
    DockAtStation,
}

/// One entry of a priority list. Field names match Oolite's.
///
/// Evaluation: run `preconfiguration`; test `condition` (or the negation of
/// `notcondition`; absent means true). If true, run `configuration`, then
/// return `behaviour` or descend into `truebranch`. If false, descend into
/// `falsebranch`. A branch that yields nothing falls through to the next entry.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Priority {
    /// For logs and authoring only.
    #[serde(default)]
    pub label: Option<String>,
    #[serde(default)]
    pub preconfiguration: Option<Configuration>,
    #[serde(default)]
    pub condition: Option<Condition>,
    #[serde(default)]
    pub notcondition: Option<Condition>,
    #[serde(default)]
    pub configuration: Option<Configuration>,
    #[serde(default)]
    pub behaviour: Option<Behaviour>,
    /// Seconds until the tree is evaluated again. Required with `behaviour`.
    #[serde(default)]
    pub reconsider: Option<f32>,
    #[serde(default)]
    pub truebranch: Vec<Priority>,
    #[serde(default)]
    pub falsebranch: Vec<Priority>,
}

/// A named AI role, e.g. `"core:pirate"`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AiRoleDef {
    pub id: String,
    pub priorities: Vec<Priority>,
}

impl AiRoleDef {
    /// Check the tree is well-formed. The top-level list must end in an
    /// unconditional behaviour, so evaluation always yields one.
    pub fn validate(&self) -> Result<(), String> {
        validate_list(&self.priorities, "priorities")?;
        let last = self
            .priorities
            .last()
            .expect("validate_list rejects empty lists");
        if last.condition.is_some() || last.notcondition.is_some() || last.behaviour.is_none() {
            return Err("the last top-level entry must be an unconditional behaviour".into());
        }
        Ok(())
    }
}

fn validate_list(list: &[Priority], path: &str) -> Result<(), String> {
    if list.is_empty() {
        return Err(format!("{path}: empty list"));
    }
    for (i, p) in list.iter().enumerate() {
        let here = match &p.label {
            Some(l) => format!("{path}[{i}] ({l})"),
            None => format!("{path}[{i}]"),
        };
        if p.condition.is_some() && p.notcondition.is_some() {
            return Err(format!("{here}: both condition and notcondition"));
        }
        if p.behaviour.is_some() && !p.truebranch.is_empty() {
            return Err(format!(
                "{here}: truebranch is unreachable after a behaviour"
            ));
        }
        if p.behaviour.is_none() && p.truebranch.is_empty() && p.falsebranch.is_empty() {
            return Err(format!("{here}: no behaviour and no branch"));
        }
        match (p.behaviour, p.reconsider) {
            (Some(_), None) => return Err(format!("{here}: behaviour needs reconsider")),
            (None, Some(_)) => return Err(format!("{here}: reconsider without behaviour")),
            (_, Some(r)) if !(r > 0.0 && r.is_finite()) => {
                return Err(format!("{here}: reconsider must be positive, got {r}"))
            }
            _ => {}
        }
        if !p.truebranch.is_empty() {
            validate_list(&p.truebranch, &format!("{here}.truebranch"))?;
        }
        if !p.falsebranch.is_empty() {
            validate_list(&p.falsebranch, &format!("{here}.falsebranch"))?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn act(b: Behaviour) -> Priority {
        Priority {
            behaviour: Some(b),
            reconsider: Some(5.0),
            ..Priority::default()
        }
    }

    fn role(priorities: Vec<Priority>) -> AiRoleDef {
        AiRoleDef {
            id: "t:role".into(),
            priorities,
        }
    }

    #[test]
    fn parses_oolite_shaped_ron_with_implicit_some() {
        let text = r#"#![enable(implicit_some)]
            (id: "t:pirate", priorities: [
                (condition: losing_combat, behaviour: flee_combat, reconsider: 5.0),
                (label: "fight", condition: in_combat, truebranch: [
                    (configuration: acquire_nearest_enemy, behaviour: destroy_current_target, reconsider: 5.0),
                ]),
                (behaviour: idle, reconsider: 10.0),
            ])"#;
        let r: AiRoleDef = ron::from_str(text).unwrap();
        assert_eq!(r.priorities.len(), 3);
        assert_eq!(
            r.priorities[1].truebranch[0].configuration,
            Some(Configuration::AcquireNearestEnemy)
        );
        r.validate().unwrap();
    }

    #[test]
    fn misspelled_primitive_fails_at_parse() {
        let text = r#"#![enable(implicit_some)]
            (id: "t", priorities: [(behaviour: idel, reconsider: 1.0)])"#;
        assert!(ron::from_str::<AiRoleDef>(text).is_err());
    }

    #[test]
    fn last_entry_must_be_unconditional() {
        let mut p = act(Behaviour::Idle);
        p.condition = Some(Condition::InCombat);
        assert!(role(vec![p]).validate().is_err());
        assert!(role(vec![]).validate().is_err());
        assert!(role(vec![act(Behaviour::Idle)]).validate().is_ok());
    }

    #[test]
    fn rejects_ambiguous_or_dead_entries() {
        let both = Priority {
            condition: Some(Condition::InCombat),
            notcondition: Some(Condition::LosingCombat),
            ..act(Behaviour::Idle)
        };
        let dead = Priority {
            truebranch: vec![act(Behaviour::Idle)],
            ..act(Behaviour::Idle)
        };
        let empty = Priority {
            condition: Some(Condition::InCombat),
            ..Priority::default()
        };
        let no_timer = Priority {
            behaviour: Some(Behaviour::Idle),
            ..Priority::default()
        };
        let zero = Priority {
            reconsider: Some(0.0),
            ..act(Behaviour::Idle)
        };
        for bad in [both, dead, empty, no_timer, zero] {
            let r = role(vec![bad.clone(), act(Behaviour::Idle)]);
            assert!(r.validate().is_err(), "should reject {bad:?}");
        }
    }

    #[test]
    fn errors_name_the_nested_entry() {
        let nested = Priority {
            label: Some("fight".into()),
            condition: Some(Condition::InCombat),
            truebranch: vec![Priority {
                behaviour: Some(Behaviour::Idle),
                ..Priority::default()
            }],
            ..Priority::default()
        };
        let err = role(vec![nested, act(Behaviour::Idle)])
            .validate()
            .unwrap_err();
        assert!(err.contains("priorities[0] (fight).truebranch[0]"), "{err}");
    }
}
