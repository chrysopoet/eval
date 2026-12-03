//! Text for people. The machine-readable form is JSON, from `show`.

use std::fmt::Write;

use ledgerbook::domain::{Direction, Observation, Run, Value};
use ledgerbook::summary::{self, Comparison, GroupSummary, NumberSummary};

pub fn list(runs: &[Run]) -> String {
    let mut out = String::new();
    for run in runs {
        let group = run.data.group.as_deref().unwrap_or("-");
        let observations: Vec<String> = run.data.observations.iter().map(describe).collect();
        let _ = writeln!(
            out,
            "{}\t{}\t{}\t{}",
            run.id.0,
            run.data.measurement,
            group,
            observations.join("  ")
        );
    }
    out
}

pub fn summary(groups: &[GroupSummary]) -> String {
    if groups.is_empty() {
        return "no runs carry that observation\n".to_string();
    }
    groups.iter().map(group_line).collect()
}

/// The comparison of two groups. `a` is the baseline; the difference is `b` minus `a`.
pub fn compare(
    a: &GroupSummary,
    b: &GroupSummary,
    number_a: &NumberSummary,
    number_b: &NumberSummary,
) -> String {
    let comparison = summary::compare(&number_a.spread, &number_b.spread);
    let mut out = String::new();
    let _ = write!(out, "{}", group_line(a));
    let _ = write!(out, "{}", group_line(b));
    let _ = writeln!(
        out,
        "difference of medians (b - a): {}",
        comparison.difference
    );
    let _ = writeln!(out, "verdict: {}", verdict(a, b, number_a, &comparison));
    out
}

fn verdict(
    a: &GroupSummary,
    b: &GroupSummary,
    number: &NumberSummary,
    comparison: &Comparison,
) -> String {
    if comparison.within_spread {
        return "within the noise: the spreads overlap".to_string();
    }
    match number.better {
        Direction::NoPreference => {
            "the spreads do not overlap; no direction is set for this observation".to_string()
        }
        Direction::LowerIsBetter | Direction::HigherIsBetter => {
            let b_moved_up = comparison.difference > 0.0;
            let b_is_better = b_moved_up == (number.better == Direction::HigherIsBetter);
            let winner = if b_is_better { &b.key } else { &a.key };
            format!("{winner} is better, and the spreads do not overlap")
        }
    }
}

fn group_line(group: &GroupSummary) -> String {
    let mut parts = vec![group.key.clone(), format!("runs={}", group.runs)];
    if let Some(number) = &group.number {
        let spread = &number.spread;
        parts.push(format!("n={}", spread.count));
        parts.push(format!("min={}", spread.min));
        parts.push(format!("median={}", spread.median));
        parts.push(format!("max={}", spread.max));
        parts.push(format!("{} ({})", number.unit, better_text(number.better)));
    }
    if let Some(flags) = &group.flags {
        parts.push(format!("passed={}/{}", flags.passed, flags.total));
    }
    format!("{}\n", parts.join("\t"))
}

fn better_text(direction: Direction) -> &'static str {
    match direction {
        Direction::LowerIsBetter => "lower is better",
        Direction::HigherIsBetter => "higher is better",
        Direction::NoPreference => "no preference",
    }
}

fn describe(observation: &Observation) -> String {
    let name = &observation.name;
    match &observation.value {
        Value::Number { value, unit, .. } => format!("{name}={value} {unit}"),
        Value::Flag(true) => format!("{name}=pass"),
        Value::Flag(false) => format!("{name}=fail"),
        Value::Text(text) => format!("{name}={text:?}"),
        Value::Predicted {
            predicted,
            measured,
            unit,
        } => {
            format!("{name}=predicted {predicted} measured {measured} {unit}")
        }
    }
}
