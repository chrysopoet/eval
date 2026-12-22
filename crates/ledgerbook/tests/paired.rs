use ledgerbook::domain::{Direction, Observation, Run, RunData, RunId, Value};
use ledgerbook::pairing::analyse;

fn row(group: &str, case: i64, value: f64) -> Run {
    Run {
        id: RunId(case),
        data: RunData {
            measurement: "time".into(),
            group: Some(group.into()),
            recorded_at_ms: 0,
            conditions: [("case".into(), case.to_string())].into(),
            observations: vec![Observation {
                name: "elapsed".into(),
                value: Value::Number {
                    value,
                    unit: "ms".into(),
                    better: Direction::LowerIsBetter,
                },
            }],
            raw: None,
        },
    }
}

#[test]
fn exclusions_and_pair_medians_are_independent_of_order() {
    let mut runs = vec![row("other", 0, 0.0), row("a", 9, 0.0), row("b", 10, 0.0)];
    runs[0].data.observations[0].value = Value::Flag(true);
    runs[2].data.conditions.clear();
    let mut failed = row("b", 9, 0.0);
    failed.data.observations[0].value = Value::Flag(false);
    failed.data.observations.push(Observation {
        name: "completed".into(),
        value: Value::Flag(false),
    });
    runs.push(failed);
    runs.push(row("b", 11, 0.0));
    runs[4].data.observations[0].name = "other".into();
    for i in 0..7 {
        let (a, b) = [(0.0, 1.0), (1.0, 100.0), (100.0, 101.0)][i % 3];
        runs.push(row("a", i as i64, a));
        runs.push(row("b", i as i64, b));
    }
    let check = |rows: &[Run]| analyse(rows, "elapsed", "a", "b", "case", false);
    let result = check(&runs).unwrap();
    assert_eq!(result.test.median_difference, 1.0);
    assert_eq!(result.a.unmatched, 1);
    assert_eq!(result.b.failed, 1);
    assert_eq!(result.b.missing_key, 1);
    assert_eq!(result.b.missing_observation, 1);
    runs.reverse();
    assert_eq!(check(&runs).unwrap(), result);
    assert!(analyse(&runs, "elapsed", "a", "a", "case", false).is_err());
    assert!(analyse(&runs, "elapsed", "a", "b", "case", true).is_err());
    assert!(check(&runs[4..]).is_err());
    for value in [
        Value::Flag(true),
        Value::Number {
            value: 1.0,
            unit: "s".into(),
            better: Direction::LowerIsBetter,
        },
        Value::Number {
            value: 1.0,
            unit: "ms".into(),
            better: Direction::HigherIsBetter,
        },
    ] {
        runs[0].data.observations[0].value = value;
        assert!(check(&runs).is_err());
    }
}
