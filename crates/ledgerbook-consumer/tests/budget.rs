//! A scripted policy check. Every case is independently verified.
use ledgerbook::domain::{Direction, Observation, Run, RunData, RunId, Value};
use ledgerbook::pairing::analyse;
use ledgerbook::summary::{summarise, Runs, Side};

fn number(name: &str, value: f64, unit: &str) -> Observation {
    Observation {
        name: name.into(),
        value: Value::Number {
            value,
            unit: unit.into(),
            better: Direction::LowerIsBetter,
        },
    }
}

fn flag(name: &str, value: bool) -> Observation {
    Observation {
        name: name.into(),
        value: Value::Flag(value),
    }
}

fn replay(regression: bool) -> Vec<Run> {
    let mut runs = Vec::new();
    for case in 1..=8 {
        for group in ["baseline", "candidate"] {
            let candidate = group == "candidate";
            let regressed = regression && candidate;
            let timeout = case == 8 || (regressed && case == 7);
            let verified = !(timeout || regressed && case == 1);
            let tokens = if candidate { 80.0 } else { 100.0 };
            let discarded = if regressed { 6.0 } else { 2.0 };
            let data = RunData {
                measurement: "tasks".into(),
                group: Some(group.into()),
                recorded_at_ms: 0,
                conditions: [("case".into(), case.to_string())].into(),
                observations: vec![
                    flag("completed", !timeout),
                    flag("verified", verified),
                    flag("timeout", timeout),
                    number("tokens", tokens + f64::from(case), "tokens"),
                    number("discarded", discarded, "ms"),
                ],
                raw: None,
            };
            data.validate().unwrap();
            runs.push(Run {
                id: RunId(runs.len() as i64 + 1),
                data,
            });
        }
    }
    runs
}

#[test]
fn savings_require_matched_verdicts_and_no_extra_timeouts_or_discarded_time() {
    for regression in [true, false] {
        let runs = replay(regression);
        let tokens = analyse(&runs, "tokens", "baseline", "candidate", "case", true).unwrap();
        assert_eq!(tokens.test.pairs, 8);
        assert_eq!(tokens.test.median_difference, -20.0);
        assert_eq!(tokens.test.p_value, 0.0078125);
        let counts = |name| {
            summarise(&runs, name, Runs::All)
                .unwrap()
                .into_iter()
                .map(|s| {
                    let flags = s.flags.unwrap();
                    assert_eq!(flags.total, 8);
                    flags.completed
                })
                .collect::<Vec<_>>()
        };
        let verified = counts("verified");
        let timeouts = counts("timeout");
        let discarded: Vec<f64> = summarise(&runs, "discarded", Runs::All)
            .unwrap()
            .into_iter()
            .map(|s| s.number.unwrap().values.iter().sum())
            .collect();
        let same_outcomes = runs.as_chunks::<2>().0.iter().all(|pair| {
            let verdict = |r: &Run| {
                r.data
                    .observations
                    .iter()
                    .find(|o| o.name == "verified")
                    .unwrap()
                    .value
                    .clone()
            };
            pair[0].data.conditions == pair[1].data.conditions
                && verdict(&pair[0]) == verdict(&pair[1])
        });
        let accept = tokens.test.better == Some(Side::B)
            && same_outcomes
            && timeouts[1] <= timeouts[0]
            && discarded[1] <= discarded[0];
        assert_eq!(verified, [7, if regression { 5 } else { 7 }]);
        assert_eq!(timeouts, [1, if regression { 2 } else { 1 }]);
        assert_eq!(discarded, [16.0, if regression { 48.0 } else { 16.0 }]);
        assert_ne!(accept, regression);
    }
}
