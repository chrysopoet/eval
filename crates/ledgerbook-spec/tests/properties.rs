//! Properties of the spec format, over generated specs: a grid makes the cells it should, time limits
//! mean what they say, an escaped brace comes back unchanged, and no text, however broken, makes the
//! reader panic. The values are the same on every run.

use std::collections::BTreeMap;
use std::time::Duration;

use ledgerbook_spec::{parse_timeout, Spec, SpecError, MAX_CELLS, MAX_COPIES};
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

/// A spec with `copies = n` is read only when n is a whole number from 1 to 64, and each of its runs
/// then records n as the condition `copies`.
#[test]
fn copies_are_read_only_from_1_to_64_and_become_a_condition() {
    property(-100i64..200, |n| {
        let text = format!(
            "spec = 1\nmeasurement = \"m\"\ncommand = [\"bench\"]\ntimeout = \"1m\"\nrepeat = 1\ncopies = {n}\n"
        );
        match Spec::parse(&text) {
            Ok(spec) => {
                prop_assert!((1..=i64::from(MAX_COPIES)).contains(&n), "{} was read", n);
                let cell = &spec.cells().unwrap()[0];
                prop_assert_eq!(spec.copies_for(cell).unwrap(), Some(n as u32));
                let copies = n.to_string();
                prop_assert_eq!(
                    spec.conditions_for(cell).get("copies").cloned(),
                    Some(copies)
                );
            }
            Err(error) => {
                prop_assert!(
                    !(1..=i64::from(MAX_COPIES)).contains(&n),
                    "{}: {}",
                    n,
                    error
                );
                prop_assert!(matches!(error, SpecError::Invalid(_)));
            }
        }
        Ok(())
    });
}

/// RFC 6901 escaping: `~` is written `~0` and `/` is written `~1`.
fn escape(key: &str) -> String {
    key.replace('~', "~0").replace('/', "~1")
}

/// An `[[observe]]` entry whose pointer names a path of keys, any keys, escaped as RFC 6901 says,
/// reads the number at the end of that path, and nothing else.
#[test]
fn an_escaped_pointer_reads_the_number_at_its_path() {
    let key = prop_oneof!["[a-z~/0-9]{0,6}", any::<String>()];
    property(
        (proptest::collection::vec(key, 1..5), any::<i32>()),
        |(keys, number)| {
            let mut document = serde_json::json!(number);
            for key in keys.iter().rev() {
                document = serde_json::json!({ "Other!": "x", key.as_str(): document });
            }
            let pointer: String = keys.iter().map(|k| format!("/{}", escape(k))).collect();
            let mut table = toml::Table::new();
            table.insert("spec".into(), toml::Value::Integer(1));
            table.insert("measurement".into(), "m".into());
            table.insert("command".into(), toml::Value::Array(vec!["bench".into()]));
            table.insert("timeout".into(), "1m".into());
            table.insert("repeat".into(), toml::Value::Integer(1));
            let mut entry = toml::Table::new();
            entry.insert("name".into(), "value".into());
            entry.insert("pointer".into(), pointer.clone().into());
            entry.insert("unit".into(), "ms".into());
            table.insert(
                "observe".into(),
                toml::Value::Array(vec![toml::Value::Table(entry)]),
            );
            let spec = Spec::parse(&toml::to_string(&table).unwrap())
                .map_err(|e| TestCaseError::fail(format!("{pointer:?}: {e}")))?;
            let read = spec
                .read_observations(document.to_string().as_bytes())
                .map_err(|e| TestCaseError::fail(format!("{pointer:?}: {e}")))?;
            prop_assert_eq!(read.len(), 1);
            prop_assert_eq!(
                &read[0].value,
                &ledgerbook::domain::Value::Number {
                    value: f64::from(number),
                    unit: "ms".into(),
                    better: ledgerbook::domain::Direction::NoPreference,
                }
            );
            Ok(())
        },
    );
}

/// Fuzz: reading the values a spec observes from any output answers, and never panics.
#[test]
fn reading_observations_survives_any_output() {
    let spec = Spec::parse(
        "spec = 1\nmeasurement = \"m\"\ncommand = [\"bench\"]\ntimeout = \"1m\"\nrepeat = 1\n[[observe]]\nname = \"a\"\npointer = \"/a/0\"\nunit = \"ms\"\n[[observe]]\nname = \"b\"\npointer = \"/b\"\nkind = \"text\"\n",
    )
    .unwrap();
    property(proptest::collection::vec(any::<u8>(), 0..300), |bytes| {
        let _ = spec.read_observations(&bytes);
        Ok(())
    });
    property(
        prop_oneof![
            any::<String>(),
            r#"\{"a": \[[0-9a-z"]{0,4}\], "b": [0-9a-z"]{0,4}\}"#
        ],
        |text| {
            let _ = spec.read_observations(text.as_bytes());
            Ok(())
        },
    );
}
