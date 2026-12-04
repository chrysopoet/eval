//! Properties of the spec format, over generated specs: a grid makes the cells it should, time limits
//! mean what they say, an escaped brace comes back unchanged, and no text, however broken, makes the
//! reader panic. The values are the same on every run.

use std::collections::BTreeMap;
use std::time::Duration;

use ledgerbook_spec::{parse_timeout, Spec, SpecError, MAX_CELLS};
use ledgerbook_testkit::property;
use ledgerbook_testkit::proptest;
use ledgerbook_testkit::proptest::prelude::*;

/// A grid value as TOML writes it: a number or a word.
fn grid_value() -> impl Strategy<Value = toml::Value> {
    prop_oneof![
        any::<i32>().prop_map(|n| toml::Value::Integer(i64::from(n))),
        "[a-z0-9]{1,6}".prop_map(toml::Value::String),
    ]
}

/// The parameters of a grid: one to eight names, each with one to six values, so a grid can be
/// small and can be far over the limit of cells.
fn grid() -> impl Strategy<Value = BTreeMap<String, Vec<toml::Value>>> {
    proptest::collection::btree_map(
        "[a-z][a-z0-9_]{0,5}",
        proptest::collection::vec(grid_value(), 1..7),
        1..9,
    )
}

fn render(value: &toml::Value) -> String {
    match value {
        toml::Value::Integer(n) => n.to_string(),
        toml::Value::String(s) => s.clone(),
        other => panic!("{other:?}"),
    }
}

/// The text of a spec with this command and grid.
fn spec_text(command: Vec<String>, grid: &BTreeMap<String, Vec<toml::Value>>) -> String {
    let mut table = toml::Table::new();
    table.insert("spec".into(), toml::Value::Integer(1));
    table.insert("measurement".into(), "m".into());
    table.insert(
        "command".into(),
        toml::Value::Array(command.into_iter().map(Into::into).collect()),
    );
    table.insert("timeout".into(), "1m".into());
    table.insert("repeat".into(), toml::Value::Integer(1));
    if !grid.is_empty() {
        let grid: toml::Table = grid
            .iter()
            .map(|(k, v)| (k.clone(), toml::Value::Array(v.clone())))
            .collect();
        table.insert("grid".into(), toml::Value::Table(grid));
    }
    toml::to_string(&table).expect("a spec is TOML")
}

#[test]
fn a_time_limit_means_its_number_and_its_unit() {
    let unit = prop_oneof![
        Just(("ms", 1u64)),
        Just(("s", 1000)),
        Just(("m", 60_000)),
        Just(("h", 3_600_000))
    ];
    property((1u64..1_000_000, unit), |(n, (suffix, millis))| {
        prop_assert_eq!(
            parse_timeout(&format!("{n}{suffix}")),
            Ok(Duration::from_millis(n * millis))
        );
        Ok(())
    });
    property(Just(()), |()| {
        for zero in ["0ms", "0s", "0m", "0h", "00s"] {
            prop_assert!(parse_timeout(zero).is_err(), "{}", zero);
        }
        Ok(())
    });
}

#[test]
fn a_time_limit_that_is_read_is_more_than_zero_and_no_text_makes_the_reader_panic() {
    property(
        prop_oneof![any::<String>(), "[0-9]{0,8}(ms|s|m|h|d)?", "[ -~]{0,12}"],
        |text| {
            if let Ok(limit) = parse_timeout(&text) {
                prop_assert!(!limit.is_zero(), "{:?} gave a limit of zero", text);
            }
            Ok(())
        },
    );
}

#[test]
fn a_grid_makes_every_combination_of_its_values_or_is_refused_when_too_large() {
    let (small, large) = (std::cell::Cell::new(0), std::cell::Cell::new(0));
    property(grid(), |grid| {
        let spec = Spec::parse(&spec_text(vec!["bench".into()], &grid));
        let spec = spec.map_err(|e| TestCaseError::fail(format!("{e}")))?;
        let product: usize = grid.values().map(Vec::len).product();
        match spec.cells() {
            Ok(cells) => {
                small.set(small.get() + 1);
                prop_assert!(product <= MAX_CELLS);
                prop_assert_eq!(cells.len(), product);
                for cell in &cells {
                    let names: Vec<&str> = cell.params.iter().map(|(n, _)| n.as_str()).collect();
                    let expected: Vec<&str> = grid.keys().map(String::as_str).collect();
                    prop_assert_eq!(names, expected, "the parameters are in name order");
                    for (name, value) in &cell.params {
                        prop_assert!(grid[name].iter().any(|v| render(v) == value.render()));
                    }
                }
            }
            Err(error) => {
                large.set(large.get() + 1);
                prop_assert!(
                    product > MAX_CELLS,
                    "{} for a grid of {} cells",
                    error,
                    product
                );
                prop_assert_eq!(error, SpecError::TooLarge(product));
            }
        }
        Ok(())
    });
    assert!(
        small.get() > 20 && large.get() > 20,
        "both branches ran: {} and {}",
        small.get(),
        large.get()
    );
}

#[test]
fn a_placeholder_is_filled_with_the_value_of_its_cell() {
    property(grid(), |grid| {
        let mut command = vec!["bench".to_string()];
        command.extend(grid.keys().map(|name| format!("--{name}={{{name}}}")));
        let spec = Spec::parse(&spec_text(command, &grid))
            .map_err(|e| TestCaseError::fail(format!("{e}")))?;
        let Ok(cells) = spec.cells() else {
            return Ok(());
        };
        for cell in &cells {
            let filled = spec.command_for(cell).unwrap().expect("a command");
            let expected: Vec<String> = std::iter::once("bench".to_string())
                .chain(
                    cell.params
                        .iter()
                        .map(|(name, value)| format!("--{name}={}", value.render())),
                )
                .collect();
            prop_assert_eq!(filled, expected);
        }
        Ok(())
    });
}

#[test]
fn text_with_its_braces_doubled_comes_back_unchanged() {
    property(any::<String>(), |text| {
        let escaped = text.replace('{', "{{").replace('}', "}}");
        let spec = Spec::parse(&spec_text(vec!["bench".into(), escaped], &BTreeMap::new()));
        let spec = spec.map_err(|e| TestCaseError::fail(format!("{e}")))?;
        let cells = spec.cells().unwrap();
        prop_assert_eq!(
            spec.command_for(&cells[0]).unwrap().expect("a command"),
            vec!["bench".to_string(), text]
        );
        Ok(())
    });
}

/// Fuzz: the reader answers for any text, and never panics.
#[test]
fn the_reader_survives_any_text() {
    property(any::<String>(), |text| {
        if let Ok(spec) = Spec::parse(&text) {
            let _ = spec.cells();
        }
        Ok(())
    });
    property(proptest::collection::vec(any::<u8>(), 0..300), |bytes| {
        let _ = Spec::parse(&String::from_utf8_lossy(&bytes));
        Ok(())
    });
}

/// Fuzz: a valid spec with one character changed, deleted or doubled is answered, never a panic.
#[test]
fn the_reader_survives_a_valid_spec_with_one_change() {
    property(
        (grid(), any::<prop::sample::Index>(), any::<char>(), 0u8..3),
        |(grid, at, with, how)| {
            let mut chars: Vec<char> = spec_text(vec!["bench".into(), "{x}".into()], &grid)
                .chars()
                .collect();
            let at = at.index(chars.len());
            match how {
                0 => chars[at] = with,
                1 => {
                    chars.remove(at);
                }
                _ => chars.insert(at, with),
            }
            if let Ok(spec) = Spec::parse(&chars.into_iter().collect::<String>()) {
                let _ = spec.cells();
            }
            Ok(())
        },
    );
}
