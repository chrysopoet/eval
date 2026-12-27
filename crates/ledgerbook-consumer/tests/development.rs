use ledgerbook::development::query;
use ledgerbook::domain::{Conditions, Direction, Observation, Run, RunData, RunId, Value};
use ledgerbook::summary::{compare_groups, summarise, Runs};

fn conditions() -> Conditions {
    [
        ("split".into(), "development".into()),
        ("revision".into(), "r1".into()),
        ("limit".into(), "60".into()),
    ]
    .into()
}

fn run(id: i64, group: &str, completed: bool, rate: Option<f64>) -> Run {
    let mut observations = vec![
        Observation {
            name: "completed".into(),
            value: Value::Flag(completed),
        },
        Observation {
            name: "timed_out".into(),
            value: Value::Flag(!completed),
        },
    ];
    if let Some(value) = rate {
        observations.push(Observation {
            name: "verified".into(),
            value: Value::Number {
                value,
                unit: "tasks/h".into(),
                better: Direction::HigherIsBetter,
            },
        });
    }
    let data = RunData {
        measurement: "tasks".into(),
        group: Some(group.into()),
        recorded_at_ms: id,
        conditions: conditions(),
        observations,
        raw: Some("local payload".into()),
    };
    data.validate().unwrap();
    Run {
        id: RunId(id),
        data,
    }
}

#[test]
fn composed_queries_preserve_gaps_and_match_the_direct_comparison() {
    let mut runs = [
        run(1, "a", true, Some(4.0)),
        run(2, "b", true, Some(6.0)),
        run(3, "b", false, Some(99.0)),
        run(4, "a", true, None),
        run(5, "a", true, Some(90.0)),
        run(6, "a", true, Some(80.0)),
        run(7, "a", true, Some(70.0)),
    ];
    runs[4].data.conditions.insert("limit".into(), "90".into());
    runs[5]
        .data
        .conditions
        .insert("split".into(), "sealed".into());
    runs[6].data.conditions.remove("split");
    let read = |name| query(&runs, "tasks", &conditions(), name).unwrap();
    let rates = read("verified");
    assert_eq!(rates.attempts.len(), 5);
    assert_eq!(rates.attempts[2].timed_out, Some(true));
    assert_eq!(rates.attempts[2].completed, Some(false));
    assert!(!rates.attempts[3].observed);
    assert!(!rates.attempts[4].comparable);
    assert_eq!(rates.attempts[4].conditions["limit"], "90");
    let direct = summarise(&runs[..4], "verified", Runs::Completed).unwrap();
    assert_eq!(rates.groups, direct);
    assert_eq!(rates.groups[0].number.as_ref().unwrap().values, [4.0]);
    assert_eq!(rates.groups[1].number.as_ref().unwrap().values, [6.0]);
    assert_eq!(rates.groups[1].not_completed, 1);
    let composed = compare_groups("verified", &rates.groups[0], &rates.groups[1]).unwrap();
    assert_eq!(
        composed,
        compare_groups("verified", &direct[0], &direct[1]).unwrap()
    );
    let completed = read("completed");
    let flags = completed.groups[1].flags.as_ref().unwrap();
    assert_eq!((flags.completed, flags.total), (1, 2));
    let absent = read("absent");
    assert!(absent.groups.is_empty());
    assert!(absent.attempts.iter().all(|row| !row.observed));
}
