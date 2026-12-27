use ledgerbook::domain::{Direction, Observation, Run, RunData, RunId, Value};
use ledgerbook::summary::{summarise, Runs};

fn request(id: i64, group: &str, elapsed: f64, peak: f64, completed: bool) -> Run {
    let mut observations = vec![
        Observation {
            name: "completed".into(),
            value: Value::Flag(completed),
        },
        Observation {
            name: "wall_time".into(),
            value: Value::Number {
                value: elapsed,
                unit: "ms".into(),
                better: Direction::LowerIsBetter,
            },
        },
        Observation {
            name: "startup".into(),
            value: Value::Predicted {
                predicted: 100.0,
                measured: peak,
                unit: "MiB".into(),
            },
        },
    ];
    if completed {
        observations.push(Observation {
            name: "decode".into(),
            value: Value::Predicted {
                predicted: 200.0,
                measured: 210.0,
                unit: "MiB".into(),
            },
        });
    }
    let data = RunData {
        measurement: "requests".into(),
        recorded_at_ms: id,
        conditions: [("model".into(), "fixture".into())].into(),
        group: Some(group.into()),
        observations,
        raw: None,
    };
    data.validate().unwrap();
    Run {
        id: RunId(id),
        data,
    }
}

#[test]
fn every_attempt_costs_time_but_only_completed_phases_calibrate_the_model() {
    let runs = [
        request(1, "mixed", 10.0, 90.0, true),
        request(2, "mixed", 70.0, 400.0, false),
        request(3, "mixed", 20.0, 120.0, true),
        request(4, "none", 60.0, 500.0, false),
    ];
    let costs = summarise(&runs, "wall_time", Runs::All).unwrap();
    let elapsed = |index: usize| &costs[index].number.as_ref().unwrap().values;
    assert_eq!(elapsed(0), &[10.0, 70.0, 20.0]);
    assert_eq!(elapsed(1), &[60.0]);
    assert_eq!(elapsed(0).iter().sum::<f64>(), 100.0);
    let peaks = summarise(&runs, "startup", Runs::All).unwrap();
    assert_eq!(peaks[0].predicted.as_ref().unwrap().error.max, 300.0);
    assert_eq!(peaks[1].predicted.as_ref().unwrap().error.max, 400.0);

    let fit = summarise(&runs, "startup", Runs::Completed).unwrap();
    assert_eq!((fit[0].runs, fit[0].not_completed), (3, 1));
    let startup = &fit[0].predicted.as_ref().unwrap().error;
    assert_eq!((startup.count, startup.median), (2, 15.0));
    assert_eq!(fit[1].key, "none");
    assert_eq!((fit[1].runs, fit[1].not_completed), (1, 1));
    assert!(fit[1].predicted.is_none());

    let decode = summarise(&runs, "decode", Runs::Completed).unwrap();
    assert_eq!(decode.len(), 1);
    assert_eq!(decode[0].key, "mixed");
    assert_eq!(decode[0].not_completed, 1);
    assert_eq!(decode[0].predicted.as_ref().unwrap().error.median, 5.0);
}
