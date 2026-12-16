//! Priority-tree evaluation for NPC AI.
//!
//! Ported from `_reconsiderList` in Oolite's `oolite-priorityai.js`
//! (GPLv2-or-later, (c) 2004-2013 Giles C Williams and contributors). Modified:
//! primitives are enums dispatched through [`Senses`] instead of JS closures,
//! and a tree is validated at mod link (`AiRoleDef::validate`) instead of
//! logging an empty branch at run time.

use drift_data::{Behaviour, Condition, Configuration, Priority};

/// What a tree asks of the world: answer conditions, apply configurations.
pub trait Senses {
    fn test(&mut self, c: Condition) -> bool;
    fn configure(&mut self, c: Configuration);
}

/// The behaviour a tree chose, and seconds until it is reconsidered.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Decision {
    pub behaviour: Behaviour,
    pub reconsider: f32,
}

/// Walk `list` in order and return the first behaviour it yields.
///
/// `None` only if every entry fails; a validated role's top level cannot.
pub fn decide(list: &[Priority], senses: &mut impl Senses) -> Option<Decision> {
    for p in list {
        if let Some(c) = p.preconfiguration {
            senses.configure(c);
        }
        let met = match (p.notcondition, p.condition) {
            (Some(c), _) => !senses.test(c),
            (None, Some(c)) => senses.test(c),
            (None, None) => true,
        };
        if met {
            if let Some(c) = p.configuration {
                senses.configure(c);
            }
            if let Some(behaviour) = p.behaviour {
                // Validation requires `reconsider` with a behaviour.
                return Some(Decision {
                    behaviour,
                    reconsider: p.reconsider.unwrap_or(1.0),
                });
            }
            if let Some(d) = decide(&p.truebranch, senses) {
                return Some(d);
            }
        } else if let Some(d) = decide(&p.falsebranch, senses) {
            return Some(d);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Fixed answers, with a log of every call in order.
    #[derive(Default)]
    struct Script {
        losing: bool,
        in_combat: bool,
        log: Vec<String>,
    }

    impl Senses for Script {
        fn test(&mut self, c: Condition) -> bool {
            self.log.push(format!("test {c:?}"));
            match c {
                Condition::LosingCombat => self.losing,
                Condition::InCombat => self.in_combat,
                _ => false,
            }
        }
        fn configure(&mut self, c: Configuration) {
            self.log.push(format!("configure {c:?}"));
        }
    }

    fn act(b: Behaviour, r: f32) -> Priority {
        Priority {
            behaviour: Some(b),
            reconsider: Some(r),
            ..Priority::default()
        }
    }

    fn when(c: Condition, p: Priority) -> Priority {
        Priority {
            condition: Some(c),
            ..p
        }
    }

    #[test]
    fn first_satisfied_entry_wins() {
        let tree = [
            when(Condition::LosingCombat, act(Behaviour::FleeCombat, 5.0)),
            when(
                Condition::InCombat,
                act(Behaviour::DestroyCurrentTarget, 3.0),
            ),
            act(Behaviour::Idle, 10.0),
        ];
        let mut s = Script {
            in_combat: true,
            ..Script::default()
        };
        let d = decide(&tree, &mut s).unwrap();
        assert_eq!(
            d,
            Decision {
                behaviour: Behaviour::DestroyCurrentTarget,
                reconsider: 3.0
            }
        );

        s.losing = true;
        assert_eq!(
            decide(&tree, &mut s).unwrap().behaviour,
            Behaviour::FleeCombat
        );

        let mut calm = Script::default();
        assert_eq!(decide(&tree, &mut calm).unwrap().behaviour, Behaviour::Idle);
    }

    #[test]
    fn notcondition_inverts() {
        let tree = [Priority {
            notcondition: Some(Condition::InCombat),
            ..act(Behaviour::Idle, 1.0)
        }];
        assert!(decide(&tree, &mut Script::default()).is_some());
        assert!(decide(
            &tree,
            &mut Script {
                in_combat: true,
                ..Script::default()
            }
        )
        .is_none());
    }

    #[test]
    fn branches_descend_and_fall_through_when_empty_handed() {
        // The true branch yields nothing, so evaluation moves to the next entry,
        // as in Oolite.
        let tree = [
            Priority {
                condition: Some(Condition::InCombat),
                truebranch: vec![when(
                    Condition::LosingCombat,
                    act(Behaviour::FleeCombat, 1.0),
                )],
                falsebranch: vec![act(Behaviour::Idle, 7.0)],
                ..Priority::default()
            },
            act(Behaviour::DestroyCurrentTarget, 2.0),
        ];
        let mut fighting = Script {
            in_combat: true,
            ..Script::default()
        };
        assert_eq!(
            decide(&tree, &mut fighting).unwrap().behaviour,
            Behaviour::DestroyCurrentTarget
        );

        let mut calm = Script::default();
        assert_eq!(decide(&tree, &mut calm).unwrap().reconsider, 7.0);
    }

    #[test]
    fn preconfiguration_runs_before_the_test_and_configuration_only_on_success() {
        let entry = |c| Priority {
            preconfiguration: Some(Configuration::AcquireNearestEnemy),
            condition: Some(c),
            configuration: Some(Configuration::AcquireNearestEnemy),
            ..act(Behaviour::DestroyCurrentTarget, 1.0)
        };
        let tree = [entry(Condition::LosingCombat), act(Behaviour::Idle, 1.0)];
        let mut s = Script::default();
        decide(&tree, &mut s);
        assert_eq!(
            s.log,
            ["configure AcquireNearestEnemy", "test LosingCombat"]
        );

        let mut s = Script {
            losing: true,
            ..Script::default()
        };
        decide(&tree, &mut s);
        assert_eq!(
            s.log,
            [
                "configure AcquireNearestEnemy",
                "test LosingCombat",
                "configure AcquireNearestEnemy"
            ]
        );
    }
}
