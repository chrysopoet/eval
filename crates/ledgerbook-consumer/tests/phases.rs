use ledgerbook::domain::{Direction, Observation, Run, RunData, RunId, Value};
use ledgerbook::phases::{join, Refusal};

fn row(id: i64, attempt: &str, value: f64) -> Run {
    let data = RunData {
        measurement: "memory".into(),
        recorded_at_ms: id,
        group: Some("guest".into()),
        conditions: [
            ("split".into(), "development".into()),
            ("workload".into(), "build".into()),
            ("calibration".into(), "v1".into()),
            ("configuration".into(), "cold".into()),
            ("attempt".into(), attempt.into()),
        ]
        .into(),
        observations: vec![Observation {
            name: "startup".into(),
            value: Value::Number {
                value,
                unit: "MiB".into(),
                better: Direction::LowerIsBetter,
            },
        }],
        raw: None,
    };
    data.validate().unwrap();
    Run {
        id: RunId(id),
        data,
    }
}

#[test]
fn missing_and_failed_phases_do_not_rewrite_predictions() {
    let frozen = [row(1, "a", 9.0), row(2, "b", 7.0)];
    let mut measured = [row(3, "a", 12.0), row(4, "c", 2.0)];
    measured[0].data.observations.push(Observation {
        name: "completed".into(),
        value: Value::Flag(false),
    });
    measured[1].data.observations[0].name = "decode".into();
    let rows = join(&frozen, &measured, "memory", "startup", "MiB").unwrap();
    assert_eq!(rows.len(), 3);
    let a = &rows[&["build", "v1", "cold", "a"]];
    assert_eq!(a.prediction.as_ref().unwrap().value, Some(9.0));
    let observed = a.observation.as_ref().unwrap();
    assert_eq!(observed.completed, Some(false));
    assert_eq!(observed.value, Some(12.0));
    assert!(rows[&["build", "v1", "cold", "b"]].observation.is_none());
    let c = &rows[&["build", "v1", "cold", "c"]];
    assert!(c.prediction.is_none());
    assert_eq!(c.observation.as_ref().unwrap().value, None);
}

#[test]
fn mismatches_duplicates_and_lookahead_are_refused() {
    let frozen = [row(2, "a", 9.0)];
    let refused = |runs: &[Run]| join(&frozen, runs, "memory", "startup", "MiB").unwrap_err();
    assert_eq!(refused(&[row(1, "a", 2.0)]), Refusal::Order(RunId(1)));
    assert_eq!(refused(&frozen), Refusal::Duplicate(RunId(2)));
    assert_eq!(
        refused(&[row(3, "a", 2.0), row(4, "a", 3.0)]),
        Refusal::Duplicate(RunId(4))
    );
    let mut bad = row(3, "a", 2.0);
    bad.data
        .conditions
        .insert("split".into(), "evaluation".into());
    assert_eq!(refused(&[bad]), Refusal::Scope(RunId(3)));
    let mut bad = row(3, "a", 2.0);
    bad.data.conditions.insert("limit".into(), "60".into());
    assert_eq!(refused(&[bad]), Refusal::Mismatch(RunId(3)));
    let mut bad = row(3, "a", 2.0);
    if let Value::Number { unit, .. } = &mut bad.data.observations[0].value {
        *unit = "MB".into();
    }
    assert_eq!(refused(&[bad]), Refusal::Format(RunId(3)));
}
