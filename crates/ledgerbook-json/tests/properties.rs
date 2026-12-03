//! Properties of the JSON form of a run, over generated runs: what is written is read back, and no
//! text, however broken, makes the reader panic. The values are the same on every run.

use ledgerbook_json::{
    input_schema, observations_from_json, observations_to_json, run_data_from_json,
};
use ledgerbook_testkit::generate::valid_run;
use ledgerbook_testkit::property;
use ledgerbook_testkit::proptest;
use ledgerbook_testkit::proptest::prelude::*;
use serde_json::json;

/// A run as the text `record` reads.
fn text_of(run: &ledgerbook::domain::RunData) -> String {
    json!({
        "measurement": run.measurement,
        "group": run.group,
        "conditions": run.conditions,
        "observations": observations_to_json(&run.observations),
    })
    .to_string()
}

#[test]
fn observations_that_are_written_are_read_back_unchanged() {
    property(valid_run(), |run| {
        let back = observations_from_json(&observations_to_json(&run.observations));
        prop_assert_eq!(back, Ok(run.observations));
        Ok(())
    });
}

#[test]
fn a_run_that_is_written_as_text_is_read_back_unchanged() {
    property((valid_run(), any::<i64>()), |(run, time)| {
        let text = text_of(&run);
        let read = run_data_from_json(&text, time);
        let mut expected = run;
        expected.recorded_at_ms = time;
        expected.raw = Some(text);
        prop_assert_eq!(read, Ok(expected));
        Ok(())
    });
}

#[test]
fn a_run_with_its_own_time_is_read_with_that_time_and_the_schema_accepts_it() {
    let validator = jsonschema::validator_for(&input_schema()).expect("a valid schema");
    property(
        (valid_run(), 0..=i64::MAX, any::<i64>()),
        |(run, own, now)| {
            let mut value: serde_json::Value = serde_json::from_str(&text_of(&run)).unwrap();
            value["recorded_at_ms"] = json!(own);
            let read = run_data_from_json(&value.to_string(), now);
            prop_assert_eq!(read.map(|data| data.recorded_at_ms), Ok(own));
            prop_assert!(validator.is_valid(&value), "the schema refuses {}", value);
            Ok(())
        },
    );
}

#[test]
fn the_schema_refuses_a_time_the_reader_refuses() {
    let validator = jsonschema::validator_for(&input_schema()).expect("a valid schema");
    for time in [json!(-1), json!(1.5), json!("2026-11-29"), json!(true)] {
        let value = json!({"measurement": "m", "recorded_at_ms": time, "observations": []});
        assert!(
            run_data_from_json(&value.to_string(), 0).is_err(),
            "{value}"
        );
        assert!(!validator.is_valid(&value), "the schema accepts {value}");
    }
}

#[test]
fn the_schema_accepts_every_run_the_reader_accepts() {
    let validator = jsonschema::validator_for(&input_schema()).expect("a valid schema");
    property(valid_run(), |run| {
        let text = text_of(&run);
        prop_assert!(run_data_from_json(&text, 0).is_ok());
        let value: serde_json::Value = serde_json::from_str(&text).unwrap();
        prop_assert!(validator.is_valid(&value), "the schema refuses {}", text);
        Ok(())
    });
}

/// Fuzz: the reader answers for any text, and never panics.
#[test]
fn the_reader_survives_any_text() {
    property(any::<String>(), |text| {
        let _ = run_data_from_json(&text, 0);
        Ok(())
    });
    property(proptest::collection::vec(any::<u8>(), 0..200), |bytes| {
        let _ = run_data_from_json(&String::from_utf8_lossy(&bytes), 0);
        Ok(())
    });
}

/// Fuzz: a valid run with one character changed, deleted or doubled is answered, never a panic.
#[test]
fn the_reader_survives_a_valid_run_with_one_change() {
    property(
        (
            valid_run(),
            any::<prop::sample::Index>(),
            any::<char>(),
            0u8..3,
        ),
        |(run, at, with, how)| {
            let mut chars: Vec<char> = text_of(&run).chars().collect();
            let at = at.index(chars.len());
            match how {
                0 => chars[at] = with,
                1 => {
                    chars.remove(at);
                }
                _ => chars.insert(at, with),
            }
            let _ = run_data_from_json(&chars.into_iter().collect::<String>(), 0);
            Ok(())
        },
    );
}
