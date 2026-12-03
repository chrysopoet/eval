//! Generators of values for property tests: finite numbers with the extremes, valid names, and runs
//! that satisfy every rule. Used with [`crate::property`].

use ledgerbook::domain::{Conditions, Direction, Observation, RunData, Value};
use proptest::prelude::*;

/// A finite number, with the extremes a measurement could hold.
pub fn finite() -> impl Strategy<Value = f64> {
    prop_oneof![
        -1.0e12f64..1.0e12,
        Just(0.0),
        Just(f64::MAX),
        Just(f64::MIN),
        Just(f64::MIN_POSITIVE),
        Just(f64::EPSILON),
    ]
}

/// A valid name.
pub fn name() -> impl Strategy<Value = String> {
    "[A-Za-z0-9_.-]{1,128}"
}

/// A unit that is not blank.
pub fn unit() -> impl Strategy<Value = String> {
    "[a-zA-Z/%]{1,6}"
}

/// Any direction.
pub fn direction() -> impl Strategy<Value = Direction> {
    prop_oneof![
        Just(Direction::LowerIsBetter),
        Just(Direction::HigherIsBetter),
        Just(Direction::NoPreference)
    ]
}

/// A value of any kind.
pub fn value() -> impl Strategy<Value = Value> {
    prop_oneof![
        (finite(), unit(), direction()).prop_map(|(value, unit, better)| Value::Number {
            value,
            unit,
            better
        }),
        any::<bool>().prop_map(Value::Flag),
        any::<String>().prop_map(Value::Text),
        (finite(), finite(), unit()).prop_map(|(predicted, measured, unit)| Value::Predicted {
            predicted,
            measured,
            unit
        }),
    ]
}

/// A run that satisfies every rule: valid names, unique observation names, finite numbers.
pub fn valid_run() -> impl Strategy<Value = RunData> {
    (
        name(),
        proptest::option::of(name()),
        proptest::collection::btree_map(name(), any::<String>(), 0..5),
        proptest::collection::btree_map(name(), value(), 1..8),
        any::<i64>(),
    )
        .prop_map(
            |(measurement, group, conditions, observations, recorded_at_ms)| RunData {
                measurement,
                group,
                recorded_at_ms,
                conditions: conditions.into_iter().collect::<Conditions>(),
                observations: observations
                    .into_iter()
                    .map(|(name, value)| Observation { name, value })
                    .collect(),
                raw: None,
            },
        )
}
