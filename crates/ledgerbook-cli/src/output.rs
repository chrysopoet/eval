//! What commands print: text for people, and the same answer as JSON for scripts (principle 0005).
//! The JSON shapes are part of ledgerbook's interface: a change that breaks one is a breaking change.

use std::fmt::Write;

use ledgerbook::domain::{Direction, Observation, Run, RunId, Value, COMPLETED};
use ledgerbook::overview::MeasurementOverview;
use ledgerbook::store::ScanStats;
use ledgerbook::summary::{
    FlagComparison, GroupComparison, GroupSummary, Side, SpreadComparison, SIGNIFICANCE,
};
use ledgerbook::workflow::{utc, BATCH};
use ledgerbook_json::{self as run_json, direction_name, kind_name};
use ledgerbook_runner::RecordedRun;
use ledgerbook_spec::{Lifetime, Output};
use serde_json::{json, Value as Json};

/// A command's rendered answer in the single representation the caller requested.
#[derive(Debug)]
pub enum Answer {
    Text(String),
    Json(Json),
}

pub fn recorded(id: RunId, as_json: bool) -> Answer {
    if as_json {
        Answer::Json(json!({ "id": id.0 }))
    } else {
        Answer::Text(format!("recorded run {}\n", id.0))
    }
}

pub fn migration_preview(preview: &ledgerbook_sqlite::MigrationPreview, as_json: bool) -> Answer {
    if as_json {
        return Answer::Json(json!({
            "dry_run": true,
            "store": preview.store.display().to_string(),
            "from_version": preview.from_version,
            "to_version": preview.to_version,
            "needs_migration": preview.needs_migration,
            "migrated": false,
            "backup": preview.default_backup.as_ref().map(|p| p.display().to_string()),
            "runs": preview.runs,
            "tags": preview.tags,
            "raw_rows": preview.raw_rows,
        }));
    }
    let text = if preview.needs_migration {
        format!(
            "migrate preview: {} schema v{} -> v{} (runs={}, tags={}, raw_rows={}, backup={})\n",
            preview.store.display(),
            preview.from_version,
            preview.to_version,
            preview.runs,
            preview.tags,
            preview.raw_rows,
            preview
                .default_backup
                .as_ref()
                .map_or_else(|| "-".into(), |p| p.display().to_string())
        )
    } else {
        format!(
            "migrate preview: {} already at schema v{} (runs={}, tags={}, raw_rows={})\n",
            preview.store.display(),
            preview.from_version,
            preview.runs,
            preview.tags,
            preview.raw_rows
        )
    };
    Answer::Text(text)
}

pub fn migration_report(report: &ledgerbook_sqlite::MigrationReport, as_json: bool) -> Answer {
    if as_json {
        return Answer::Json(json!({
            "dry_run": false,
            "store": report.store.display().to_string(),
            "from_version": report.from_version,
            "to_version": report.to_version,
            "needs_migration": false,
            "migrated": report.migrated,
            "backup": report.backup.as_ref().map(|p| p.display().to_string()),
            "runs": report.runs,
            "tags": report.tags,
            "condition_sets": report.condition_sets,
            "batches": report.batches,
            "raw_rows": report.raw_rows,
        }));
    }
    let text = if report.migrated {
        format!(
            "migrated {} from schema v{} to v{} (runs={}, tags={}, condition_sets={}, batches={}, raw_rows={}, backup={})\n",
            report.store.display(),
            report.from_version,
            report.to_version,
            report.runs,
            report.tags,
            report.condition_sets,
            report.batches,
            report.raw_rows,
            report
                .backup
                .as_ref()
                .map_or_else(|| "-".into(), |p| p.display().to_string())
        )
    } else {
        format!(
            "store {} is already at schema v{} (runs={}, tags={})\n",
            report.store.display(),
            report.to_version,
            report.runs,
            report.tags
        )
    };
    Answer::Text(text)
}

/// A run's JSON with its tags (ADR yufv).
fn with_tags(run: &Run, tags: &std::collections::BTreeSet<String>) -> Json {
    let mut value = run_json::run_to_json(run);
    value["tags"] = json!(tags.iter().collect::<Vec<_>>());
    value
}

/// The runs listed, with their tags (in JSON mode), and scan/truncation diagnostics.
pub fn runs(
    runs: &[Run],
    tags: Option<&[std::collections::BTreeSet<String>]>,
    stats: ScanStats,
    as_json: bool,
) -> Answer {
    if as_json {
        let all: Vec<Json> = match tags {
            Some(tags) => runs
                .iter()
                .zip(tags)
                .map(|(run, tags)| with_tags(run, tags))
                .collect(),
            None => Vec::new(),
        };
        return Answer::Json(json!({
            "runs": all,
            "truncated": stats.truncated,
            "scanned": stats.scanned,
            "matched": stats.matched
        }));
    }
    let mut text = String::new();
    for run in runs {
        let group = run.data.group.as_deref().unwrap_or("-");
        let batch = run.data.conditions.get(BATCH).map_or("-", String::as_str);
        let observations: Vec<String> = run.data.observations.iter().map(describe).collect();
        let _ = writeln!(
            text,
            "{}\t{}\t{}\t{}\t{}\t{}",
            run.id.0,
            time_text(run.data.recorded_at_ms),
            run.data.measurement,
            group,
            batch,
            observations.join("  ")
        );
    }
    Answer::Text(text)
}

pub fn run(run: &Run, tags: &std::collections::BTreeSet<String>, as_json: bool) -> Answer {
    if as_json {
        return Answer::Json(with_tags(run, tags));
    }
    let data = &run.data;
    let mut text = String::new();
    let _ = writeln!(text, "run {}", run.id.0);
    let _ = writeln!(text, "measurement: {}", data.measurement);
    let _ = writeln!(text, "group: {}", data.group.as_deref().unwrap_or("-"));
    let _ = writeln!(text, "recorded at: {}", utc(data.recorded_at_ms));
    let _ = writeln!(text, "conditions:");
    for (key, value) in &data.conditions {
        let _ = writeln!(text, "  {key}={value}");
    }
    let _ = writeln!(text, "observations:");
    for observation in &data.observations {
        let _ = writeln!(text, "  {}", describe(observation));
    }
    if !tags.is_empty() {
        let _ = writeln!(
            text,
            "tags: {}",
            tags.iter().cloned().collect::<Vec<_>>().join(", ")
        );
    }
    Answer::Text(text)
}

/// The summaries of a measurement: for each observation, a line per group (ADR yufv).
pub fn summary(
    measurement: &str,
    summaries: &[(String, Vec<GroupSummary>)],
    as_json: bool,
) -> Answer {
    if as_json {
        let all: Vec<Json> = summaries
            .iter()
            .map(|(observation, groups)| {
                json!({
                    "observation": observation,
                    "groups": groups.iter().map(group_json).collect::<Vec<_>>(),
                })
            })
            .collect();
        return Answer::Json(json!({ "measurement": measurement, "summaries": all }));
    }
    let mut text = String::new();
    for (observation, groups) in summaries.iter().filter(|(_, groups)| !groups.is_empty()) {
        let _ = writeln!(text, "{observation}");
        for group in groups {
            let _ = write!(text, "  {}", group_line(observation, group));
        }
    }
    Answer::Text(text)
}

/// What `summary --require-completed`, `--require-one-value` (ADR j3at) and
/// `--require-median-at-most` (ADR 2etn) found: a line for each in the text, and `required` in the
/// JSON, null when none was asked for.
pub fn summary_required(
    answer: &mut Answer,
    passed: Option<&ledgerbook::summary::CompletedCheck>,
    one_value: Option<&ledgerbook::summary::OneValueCheck>,
    median_at_most: &[ledgerbook::summary::MedianBoundCheck],
) {
    let word = |met: bool| if met { "met" } else { "not met" };
    match answer {
        Answer::Text(text) => {
            if let Some(c) = passed {
                let _ = writeln!(
                    text,
                    "required: every run completed: {} ({} of {} runs failed)",
                    word(c.met),
                    c.failed,
                    c.runs
                );
            }
            if let Some(c) = one_value {
                let _ = writeln!(
                    text,
                    "required: one value of {}: {} ({} values in {} runs)",
                    c.observation,
                    word(c.met),
                    c.values,
                    c.runs
                );
            }
            for c in median_at_most {
                let over = if c.over.is_empty() {
                    String::new()
                } else {
                    format!("; over it: {}", c.over.join(", "))
                };
                let _ = writeln!(
                    text,
                    "required: median of {} at most {}: {} ({} groups{over})",
                    c.observation,
                    number_text(c.bound),
                    word(c.met),
                    c.groups
                );
            }
        }
        Answer::Json(json) => {
            let bound_json = |c: &ledgerbook::summary::MedianBoundCheck| {
                json!({
                    "observation": c.observation,
                    "bound": c.bound,
                    "met": c.met,
                    "groups": c.groups,
                    "over": c.over,
                })
            };
            let median_json = match median_at_most {
                [] => Json::Null,
                [one] => bound_json(one),
                many => Json::Array(many.iter().map(bound_json).collect()),
            };
            json["required"] = if passed.is_none()
                && one_value.is_none()
                && median_at_most.is_empty()
            {
                Json::Null
            } else {
                json!({
                    "completed": passed.map(|c| json!({ "met": c.met, "runs": c.runs, "failed": c.failed })),
                    "one_value": one_value.map(|c| json!({
                        "observation": c.observation, "met": c.met, "runs": c.runs, "values": c.values,
                    })),
                    "median_at_most": median_json,
                })
            };
        }
    }
}

/// What the store holds, one entry per measurement (ADR yufv).
pub fn measurements(all: &[MeasurementOverview], compact: bool, as_json: bool) -> Answer {
    if as_json {
        let json_all: Vec<Json> = all
            .iter()
            .map(|m| {
                let mut item = json!({
                    "measurement": m.measurement,
                    "runs": m.runs,
                    "first_recorded_ms": m.first_recorded_ms,
                    "last_recorded_ms": m.last_recorded_ms,
                    "groups": m.groups,
                    "batches": m.batches,
                    "last_batch": m.last_batch,
                    "observations": m.observations.iter().map(|o| json!({
                        "name": o.name,
                        "kind": kind_name(o.kind),
                        "unit": o.unit,
                        "better": o.better.map(direction_name),
                        "runs": o.runs,
                    })).collect::<Vec<_>>(),
                });
                if !compact {
                    item["batch_details"] = json!(m
                        .batch_details
                        .iter()
                        .map(|b| json!({
                            "id": b.id,"first_recorded_ms":b.first_recorded_ms,"runs":b.runs
                        }))
                        .collect::<Vec<_>>());
                }
                item
            })
            .collect();
        return Answer::Json(json!({ "measurements": json_all }));
    }
    let mut text = String::new();
    for m in all {
        let batches = match (&m.last_batch, m.batches) {
            (Some(last), 1) => format!("1 batch, {last}"),
            (Some(last), n) => format!("{n} batches, the last {last}"),
            (None, _) => "no batch".to_string(),
        };
        let _ = writeln!(
            text,
            "{}\t{} runs\t{} to {}\t{batches}",
            m.measurement,
            m.runs,
            time_text(m.first_recorded_ms),
            time_text(m.last_recorded_ms),
        );
        if !compact {
            for b in &m.batch_details {
                let _ = writeln!(
                    text,
                    "  batch {}\t{}\t{} runs",
                    b.id,
                    time_text(b.first_recorded_ms),
                    b.runs
                );
            }
        }
        let groups = if m.groups.is_empty() {
            "none".to_string()
        } else {
            m.groups.join(", ")
        };
        let _ = writeln!(text, "  groups: {groups}");
        let observations: Vec<String> = m
            .observations
            .iter()
            .map(|o| {
                let mut about = vec![kind_name(o.kind).to_string()];
                about.extend(o.unit.clone());
                if let Some(better) = o.better.filter(|b| *b != Direction::NoPreference) {
                    about.push(better_text(better).to_string());
                }
                format!("{} ({})", o.name, about.join(", "))
            })
            .collect();
        let _ = writeln!(text, "  observations: {}", observations.join(", "));
    }
    Answer::Text(text)
}

/// An instant for a table: UTC to the second, `2026-12-06T15:19:36Z`.
fn time_text(ms: i64) -> String {
    let full = utc(ms).to_string();
    // `2026-12-06T15:19:36.310Z` without its milliseconds.
    format!("{}Z", &full[..full.len() - 5])
}

/// The comparison of two groups. `a` is the baseline; the difference is `b` minus `a`.
pub fn comparison(
    observation: &str,
    a: &GroupSummary,
    b: &GroupSummary,
    compared: &GroupComparison,
    as_json: bool,
) -> Answer {
    let key = |side: Side| match side {
        Side::A => a.key.as_str(),
        Side::B => b.key.as_str(),
    };
    if as_json {
        let mut json = match compared {
            GroupComparison::Spread(compared) => spread_comparison_json(a, compared, key),
            GroupComparison::Flags(compared) => flag_comparison_json(compared, key),
        };
        json["required"] = Json::Null;
        json["observation"] = json!(observation);
        json["a"] = group_json(a);
        json["b"] = group_json(b);
        return Answer::Json(json);
    }
    let mut text = String::new();
    let _ = write!(
        text,
        "{}{}",
        group_line(observation, a),
        group_line(observation, b)
    );
    match compared {
        GroupComparison::Spread(compared) => spread_comparison_text(&mut text, a, compared, key),
        GroupComparison::Flags(compared) => flag_comparison_text(&mut text, compared, key),
    }
    Answer::Text(text)
}

/// A paired comparison (ADR 3e7w): the pairs, the median of their differences, and whether that
/// difference is beyond the noise. `a` is the baseline; the difference is `b` minus `a`.
pub fn paired(
    observation: &str,
    key: &str,
    a: &str,
    b: &str,
    analysis: &ledgerbook::pairing::Analysis,
    coverage: bool,
    as_json: bool,
) -> Answer {
    let paired = &analysis.test;
    if as_json {
        let mut json = json!({
            "observation": observation,
            "paired_by": key,
            "a": a,
            "b": b,
            "pairs": paired.pairs,
            "median_difference": paired.median_difference,
            "p_value": paired.p_value,
            "within_noise": paired.within_noise,
            "better": paired.better.map(|side| match side {
                Side::A => a,
                Side::B => b,
            }),
            "required": Json::Null,
        });
        if coverage {
            let excluded = |counts: &ledgerbook::pairing::Exclusions| {
                json!({
                    "failed": counts.failed,
                    "missing_key": counts.missing_key,
                    "missing_observation": counts.missing_observation,
                    "unmatched_keys": counts.unmatched,
                })
            };
            json["coverage"] = json!({
                "unit": analysis.unit,
                "differing": analysis.differing,
                "tied": paired.pairs - analysis.differing,
                "a": excluded(&analysis.a),
                "b": excluded(&analysis.b),
            });
        }
        return Answer::Json(json);
    }
    let verdict = if paired.within_noise {
        "within the noise: p is above 0.05".to_string()
    } else {
        match paired.better {
            Some(Side::A) => format!("{a} is better: p is at most 0.05"),
            Some(Side::B) => format!("{b} is better: p is at most 0.05"),
            None if analysis.direction == Direction::NoPreference => {
                "beyond the noise, but the observation has no direction".to_string()
            }
            None => "beyond the noise, but the median of paired differences is zero".to_string(),
        }
    };
    let mut text = format!(
        "paired by {key}: {} pairs of {a} and {b} ({} differing, {} tied)\nmedian of paired differences (b - a): {} {}\np (signed-rank test, two-sided, exact): {}\nverdict: {verdict}\n",
        paired.pairs,
        analysis.differing,
        paired.pairs - analysis.differing,
        number_text(paired.median_difference),
        analysis.unit,
        number_text(paired.p_value),
    );
    for (group, counts) in [(a, &analysis.a), (b, &analysis.b)] {
        let _ = writeln!(
            text,
            "{group} excluded runs: {} failed, {} missing key, {} missing observation; {} unmatched keys",
            counts.failed, counts.missing_key, counts.missing_observation, counts.unmatched
        );
    }
    Answer::Text(text)
}

/// What a comparison may be required to show of a group (ADR j3at).
#[derive(Clone, Copy)]
pub enum Rule {
    /// The verdict names the group as better.
    Better,
    /// The verdict does not name the other group as better.
    NotWorse,
}

impl Rule {
    /// The flag that asks for it.
    pub fn flag(self) -> &'static str {
        match self {
            Rule::Better => "require-better",
            Rule::NotWorse => "require-not-worse",
        }
    }

    /// The name in the JSON and the words of the text line.
    fn name(self) -> (&'static str, &'static str) {
        match self {
            Rule::Better => ("better", "is better"),
            Rule::NotWorse => ("not_worse", "is not worse"),
        }
    }
}

/// Adds to a comparison the verdict that was required of it (ADR j3at): in the text, a line, and
/// in the JSON, `required` with the group, the rule, the tolerance (ADR 2etn) and whether the
/// verdict held it.
pub fn required(
    answer: &mut Answer,
    rule: Rule,
    group: &str,
    met: bool,
    tolerance: Option<f64>,
    selection_winner: Option<Option<&str>>,
) {
    let (name, words) = rule.name();
    match answer {
        Answer::Text(text) => {
            let within = tolerance
                .map(|percent| format!(" within {} %", number_text(percent)))
                .unwrap_or_default();
            let _ = writeln!(
                text,
                "required: {group} {words}{within}: {}",
                if met { "met" } else { "not met" }
            );
        }
        Answer::Json(json) => {
            json["required"] = json!({
                "group": group, "rule": name, "met": met, "tolerance_percent": tolerance,
            });
        }
    }
    if let Some(winner) = selection_winner {
        crate::verdict::acceptance(answer, group, winner, met);
    }
}

/// Two groups of numbers or predictions (text): the difference of medians, and whether it is beyond
/// the noise.
fn spread_comparison_text<'a>(
    text: &mut String,
    a: &GroupSummary,
    compared: &SpreadComparison,
    key: impl Fn(Side) -> &'a str,
) {
    let comparison = &compared.comparison;
    let winner = compared.better.map(key);
    let reason = if comparison.p_value <= SIGNIFICANCE {
        format!("p is at most {SIGNIFICANCE}")
    } else {
        "p is above the limit, but the ranges do not overlap".to_string()
    };
    let no_direction = a
        .number
        .as_ref()
        .is_some_and(|n| n.better == Direction::NoPreference);
    let verdict = match (comparison.within_spread, winner) {
        (true, _) => format!("within the noise: p is above {SIGNIFICANCE} and the ranges overlap"),
        (false, Some(key)) => format!("{key} is better, and {reason}"),
        (false, None) if no_direction => {
            format!("beyond the noise, as {reason}; no direction is set for this observation")
        }
        (false, None) => format!("beyond the noise, as {reason}, but the medians are tied"),
    };
    let _ = writeln!(
        text,
        "difference of medians (b - a): {}",
        number_text(comparison.difference)
    );
    if let Some(signed) = compared.signed_difference {
        let _ = writeln!(
            text,
            "difference of signed error medians (b - a): {}",
            number_text(signed)
        );
    }
    let _ = writeln!(
        text,
        "p (Mann-Whitney rank test, two-sided): {}",
        p_text(comparison.p_value)
    );
    let _ = writeln!(text, "verdict: {verdict}");
}

fn spread_comparison_json<'a>(
    a: &GroupSummary,
    compared: &SpreadComparison,
    key: impl Fn(Side) -> &'a str,
) -> Json {
    let comparison = &compared.comparison;
    let winner = compared.better.map(key);
    json!({
        "kind": if a.predicted.is_some() { "predicted" } else { "number" },
        "difference": comparison.difference,
        "within_spread": comparison.within_spread,
        "better": winner,
        "signed_difference": compared.signed_difference,
        "rate_a": null,
        "rate_b": null,
        "p_value": comparison.p_value,
        "larger": null,
    })
}

/// Two groups of flags (ADR dz8c): the shares of true, their difference, and the p-value of
/// Fisher's exact test.
fn flag_comparison_text<'a>(
    text: &mut String,
    compared: &FlagComparison,
    key: impl Fn(Side) -> &'a str,
) {
    let larger = compared.larger.map(key);
    let verdict = match larger {
        None => format!("within the noise: p is above {SIGNIFICANCE}"),
        Some(key) => format!("{key} has the larger share of true, and p is at most {SIGNIFICANCE}"),
    };
    let _ = writeln!(
        text,
        "share of true: a {}%, b {}%",
        number_text(compared.rate_a),
        number_text(compared.rate_b)
    );
    let _ = writeln!(
        text,
        "difference of shares (b - a): {} percentage points",
        number_text(compared.difference)
    );
    if let Some((low, high)) = ledgerbook::summary::difference_interval(&compared.a, &compared.b) {
        let _ = writeln!(
            text,
            "95% Newcombe interval (b - a): [{} to {}] percentage points",
            number_text(low),
            number_text(high)
        );
    }
    let _ = writeln!(
        text,
        "p (Fisher's exact test, two-sided, each run taken as independent): {}",
        p_text(compared.p_value)
    );
    let _ = writeln!(text, "verdict: {verdict}");
}

fn flag_comparison_json<'a>(compared: &FlagComparison, key: impl Fn(Side) -> &'a str) -> Json {
    let larger = compared.larger.map(key);
    json!({
        "kind": "flag",
        "difference": compared.difference,
        "within_spread": null,
        "better": null,
        "signed_difference": null,
        "rate_a": compared.rate_a,
        "rate_b": compared.rate_b,
        "p_value": compared.p_value,
        "larger": larger,
    })
}

/// A p-value for people: three decimals, or two significant digits below 0.001.
pub fn p_text(p: f64) -> String {
    if p != 0.0 && p < 0.001 {
        format!("{p:.1e}")
    } else {
        format!("{p:.3}")
    }
}

fn format_command_text(value: &Json) -> String {
    match value.as_array() {
        Some(items) if !items.is_empty() => items
            .iter()
            .filter_map(Json::as_str)
            .collect::<Vec<_>>()
            .join(" "),
        _ => "none".to_string(),
    }
}

fn format_predictions_text(value: &Json) -> String {
    match value.as_object() {
        Some(map) if !map.is_empty() => map
            .iter()
            .map(|(name, cmd)| format!("{name}={}", format_command_text(cmd)))
            .collect::<Vec<_>>()
            .join(", "),
        _ => "none".to_string(),
    }
}

/// A spec, checked: its measurement, its runs per cell, and each cell as JSON or text.
pub fn spec_checked(
    spec: &ledgerbook_spec::Spec,
    hash: &str,
    cwd: &std::path::Path,
    mut cells: Vec<(usize, Json)>,
    as_json: bool,
) -> Answer {
    use ledgerbook_spec::SpecOrder;
    let (measurement, warmup, repeat, output) =
        (&spec.measurement, spec.warmup, spec.repeat, spec.output);
    let order = match spec.order {
        SpecOrder::Cells => "cells",
        SpecOrder::Interleaved => "interleaved",
        SpecOrder::Shuffled { seed: Some(_) } => "shuffled (fixed seed)",
        SpecOrder::Shuffled { seed: None } => "shuffled (seed chosen at launch)",
    };
    let service = spec.service.as_ref().map(|s| {
        let lifetime = match s.lifetime {
            Lifetime::Cell => "cell",
            Lifetime::Run => "run",
        };
        format!(
            "{lifetime}, ready within {} ms",
            s.ready_timeout.as_millis()
        )
    });
    let mut groups = std::collections::BTreeMap::<String, usize>::new();
    for (_, cell) in &mut cells {
        if let Some(group) = cell["group"].as_str() {
            *groups.entry(group.into()).or_default() += 1;
        }
        if let Some(vars) = cell["env"].as_object_mut() {
            for value in vars.values_mut() {
                *value = json!("<redacted>");
            }
        }
        for field in ["command", "prepare", "cleanup", "service"] {
            hide_args(&mut cell[field]);
        }
        if let Some(commands) = cell["predictions"].as_object_mut() {
            for command in commands.values_mut() {
                hide_args(command);
            }
        }
    }
    let warmups = cells.len() as u64 * u64::from(warmup);
    let executions = cells.len() as u64 * u64::from(repeat);
    let recorded = (output != Output::Lines).then(|| u64::from(repeat) * cells.len() as u64);
    if as_json {
        // A cell's `cell` is its position in the spec's grid, as `spec run` records it, so a subset
        // chosen with `--cell` keeps the numbers the runs have.
        let cells: Vec<Json> = cells
            .into_iter()
            .map(|(position, mut cell)| {
                cell["cell"] = json!(position);
                cell
            })
            .collect();
        return Answer::Json(json!({
            "measurement": measurement,
            "warmup": warmup,
            "repeat": repeat,
            "output": output.name(),
            "execution":{"working_directory":cwd.display().to_string(),"spec_sha256":hash,"order":order,"timeout_ms":spec.timeout.as_millis(),
            "warmups":warmups,"recorded_executions":executions,"setup_once":spec.setup().is_some(),"service":service,"http":spec.http.is_some(),"group_matches":groups},
            "recorded_runs": recorded,
            "cells": cells,
        }));
    }
    let what = match output {
        Output::One => "recorded runs",
        Output::Lines => "recorded executions, one run for each line they print,",
        Output::None => "recorded runs, with only what the runner measures,",
    };
    let group_matches_text = if groups.is_empty() {
        "none".to_string()
    } else {
        groups
            .iter()
            .map(|(k, v)| format!("{k}={v}"))
            .collect::<Vec<_>>()
            .join(", ")
    };
    let mut text = format!(
        "{measurement}: {} cells, {warmup} warm-up and {repeat} {what} each\n",
        cells.len()
    );
    let _ = writeln!(
        text,
        "cwd={} spec_sha256={hash} order={order} timeout_ms={} warmups={warmups} recorded_executions={executions}",
        cwd.display(),
        spec.timeout.as_millis()
    );
    let _ = writeln!(
        text,
        "setup_once={} service={} http={} group_matches={group_matches_text}",
        spec.setup().is_some(),
        service.as_deref().unwrap_or("none"),
        spec.http.is_some()
    );
    for (position, cell) in &cells {
        let params: Vec<String> = cell["params"]
            .as_object()
            .map(|map| {
                map.iter()
                    .map(|(name, value)| format!("{name}={}", value.as_str().unwrap_or("")))
                    .collect()
            })
            .unwrap_or_default();
        let group = cell["group"].as_str().unwrap_or("-");
        let copies = cell["copies"]
            .as_u64()
            .map_or(String::new(), |copies| format!("\tcopies {copies}"));
        let _ = writeln!(
            text,
            "cell {position}: {}\tgroup {group}{copies}",
            params.join(" ")
        );
        let _ = writeln!(
            text,
            "  prepare={} command={} predictors={} cleanup={}",
            format_command_text(&cell["prepare"]),
            format_command_text(&cell["command"]),
            format_predictions_text(&cell["predictions"]),
            format_command_text(&cell["cleanup"]),
        );
    }
    Answer::Text(text)
}

fn hide_args(command: &mut Json) {
    if let Some(args) = command.as_array_mut() {
        for arg in args.iter_mut().skip(1) {
            *arg = json!("<redacted>");
        }
    }
}

/// The runs a spec recorded, with how many completed, and their batch.
pub fn spec_run(recorded: &[RecordedRun], batch: &str, as_json: bool) -> Answer {
    let completed = recorded.iter().filter(|run| run.completed).count();
    let not_completed = recorded.len() - completed;
    if as_json {
        let runs: Vec<Json> = recorded
            .iter()
            .map(|run| json!({ "id": run.id.0, "cell": run.cell, "completed": run.completed }))
            .collect();
        return Answer::Json(json!({
            "runs": runs,
            "completed": completed,
            "not_completed": not_completed,
            "batch": batch,
            "progress_tail": []
        }));
    }
    Answer::Text(format!(
        "recorded {} runs: {completed} completed, {not_completed} not completed, batch {batch}\n",
        recorded.len()
    ))
}

fn escape_markdown_cell(s: &str) -> String {
    s.replace('\\', "\\\\")
        .replace('|', "\\|")
        .replace(['\r', '\n'], " ")
}

fn text_report(
    rows: &[ledgerbook::workflow::ReportRow],
    baseline: Option<&str>,
    markdown: bool,
) -> String {
    let mut text = String::new();
    let base = rows
        .iter()
        .find(|r| Some(r.summary.key.as_str()) == baseline);
    if markdown {
        let head = baseline.map_or(String::new(), |b| {
            format!(" Against {} |", escape_markdown_cell(b))
        });
        let rule = if baseline.is_some() { "---|" } else { "" };
        let _ = writeln!(text, "| Group | n | Missing | Counts |{head}");
        let _ = writeln!(text, "|---|---|---|---|{rule}");
    }
    for row in rows {
        let key = &row.summary.key;
        let counts = row.summary.texts.as_ref();
        let n = counts.map_or(0, |t| t.total);
        let values = counts.map_or_else(|| "values=-".to_owned(), texts_text);
        let missing = row.missing_texts();
        let against = base.map(|b| {
            if b.summary.key == *key {
                return "baseline";
            }
            match row.same_text_counts(b) {
                Some(true) => "same counts",
                Some(false) => "changed counts",
                None => "incomplete",
            }
        });
        if markdown {
            let _ = write!(
                text,
                "| {} | {n} | {missing} | {} |",
                escape_markdown_cell(key),
                escape_markdown_cell(&values)
            );
            if let Some(label) = against {
                let _ = write!(text, " {label} |");
            }
        } else {
            let _ = write!(text, "{key}\tn={n}\tmissing={missing}\t{values}");
            if let Some(label) = against {
                let _ = write!(text, "\t{label}");
            }
        }
        text.push('\n');
    }
    text
}

/// A report (ADR yufv): one row per group, as text, as Markdown, or as JSON.
pub fn report(
    observation: &str,
    baseline: Option<&str>,
    rows: &[ledgerbook::workflow::ReportRow],
    markdown: bool,
    as_json: bool,
) -> Answer {
    if as_json {
        let json_rows: Vec<Json> = rows
            .iter()
            .map(|row| {
                json!({
                    "group": group_json(&row.summary),
                    "percent": row.percent,
                    "within_spread": row.within_spread,
                    "drifted": row.drifted,
                    "drift_percent": row.drift_percent,
                })
            })
            .collect();
        return Answer::Json(
            json!({ "observation": observation, "baseline": baseline, "rows": json_rows }),
        );
    }
    let cell = |row: &ledgerbook::workflow::ReportRow| {
        let number = row.summary.number.as_ref();
        let median = number.map_or("-".to_string(), |n| number_text(n.spread.median));
        let range = number.map_or("-".to_string(), |n| {
            format!(
                "{}–{}",
                number_text(n.spread.min),
                number_text(n.spread.max)
            )
        });
        let unit = number.map_or(String::new(), |n| n.unit.clone());
        let n = number.map_or(0, |n| n.spread.count);
        let against = match (row.percent, row.within_spread) {
            (Some(percent), Some(within)) => format!(
                "{} ({})",
                percent_text(percent),
                if within { "within the noise" } else { "apart" }
            ),
            (None, Some(within)) => (if within { "within the noise" } else { "apart" }).to_string(),
            _ if Some(row.summary.key.as_str()) == baseline => "baseline".to_string(),
            _ => "-".to_string(),
        };
        let drift = match (row.drifted, row.drift_percent) {
            (Some(true), Some(percent)) => format!("drifted {}", percent_text(percent)),
            (Some(true), None) => "drifted".to_string(),
            _ => String::new(),
        };
        (
            row.summary.key.clone(),
            n,
            median,
            range,
            unit,
            against,
            drift,
        )
    };
    // Without a baseline there is nothing to be against, so that column is left out.
    let mut text = String::new();
    if rows.iter().any(|r| r.summary.texts.is_some()) {
        text = text_report(rows, baseline, markdown);
    } else if markdown {
        let against_head = baseline.map_or(String::new(), |b| {
            format!(" Against {} |", escape_markdown_cell(b))
        });
        let against_rule = if baseline.is_some() { "---|" } else { "" };
        let _ = writeln!(
            text,
            "| Group | n | Median | Range | Unit |{against_head} Drift |"
        );
        let _ = writeln!(text, "|---|---|---|---|---|{against_rule}---|");
        for row in rows {
            let (key, n, median, range, unit, against, drift) = cell(row);
            let against = if baseline.is_some() {
                format!(" {} |", escape_markdown_cell(&against))
            } else {
                String::new()
            };
            let _ = writeln!(
                text,
                "| {} | {n} | {median} | {range} | {} |{against} {} |",
                escape_markdown_cell(&key),
                escape_markdown_cell(&unit),
                escape_markdown_cell(&drift)
            );
        }
    } else {
        for row in rows {
            let (key, n, median, range, unit, against, drift) = cell(row);
            let mut line = format!("{key}\tn={n}\tmedian={median}\trange={range}\t{unit}");
            if baseline.is_some() {
                line.push('\t');
                line.push_str(&against);
            }
            if !drift.is_empty() {
                line.push('\t');
                line.push_str(&drift);
            }
            let _ = writeln!(text, "{line}");
        }
    }
    Answer::Text(text)
}

/// What `tag` did.
pub fn tagged(tag: &str, removed: bool, runs: usize, changed: usize, as_json: bool) -> Answer {
    if as_json {
        return Answer::Json(
            json!({ "tag": tag, "removed": removed, "runs": runs, "changed": changed }),
        );
    }
    let verb = if removed { "taken off" } else { "put on" };
    Answer::Text(format!("tag {tag} {verb} {changed} of {runs} runs\n"))
}

/// What `rm` did.
pub fn removed(count: usize, as_json: bool) -> Answer {
    if as_json {
        Answer::Json(json!({ "removed": count }))
    } else {
        Answer::Text(format!("removed {count} runs\n"))
    }
}

/// A job that `spec run --background` started.
pub fn job_started(job: &crate::jobs::Job, as_json: bool) -> Answer {
    if as_json {
        Answer::Json(job.json())
    } else {
        Answer::Text(format!(
            "started job {}; its output is in {}; follow it with `ledgerbook status {}`\n",
            job.id,
            job.log.display(),
            job.id
        ))
    }
}

/// One job, for `status JOB`.
pub fn job(job: &crate::jobs::Job, as_json: bool) -> Answer {
    if as_json {
        Answer::Json(job.json())
    } else {
        Answer::Text(job_line(job))
    }
}

/// Every job, for `status`.
pub fn jobs(jobs: &[crate::jobs::Job], truncated: bool, as_json: bool) -> Answer {
    if as_json {
        Answer::Json(json!({
            "jobs": jobs.iter().map(crate::jobs::Job::json).collect::<Vec<_>>(),
            "truncated": truncated,
        }))
    } else {
        Answer::Text(jobs.iter().map(job_line).collect())
    }
}

fn job_line(job: &crate::jobs::Job) -> String {
    let state = match (job.state, job.exit) {
        ("finished", Some(code)) => format!("finished, exit {code}"),
        (state, _) => state.to_string(),
    };
    let runs = match (job.completed, job.not_completed) {
        (Some(completed), Some(not_completed)) => {
            format!("{completed} completed, {not_completed} not completed")
        }
        _ => "runs not counted (no batch)".to_string(),
    };
    format!(
        "{}\t{state}\t{runs}\t{}\t{}\tbatch={} log={} {}\n",
        job.id,
        job.spec,
        job.last.as_deref().unwrap_or(""),
        job.batch.as_deref().unwrap_or("-"),
        job.log.display(),
        job.recovery()
    )
}

fn group_json(group: &GroupSummary) -> Json {
    json!({
        "group": group.key,
        "runs": group.runs,
        "not_completed": group.not_completed,
        "number": group.number.as_ref().map(|n| json!({
            "unit": n.unit,
            "better": direction_name(n.better),
            "count": n.spread.count,
            "min": n.spread.min,
            "median": n.spread.median,
            "max": n.spread.max,
        })),
        "flags": group.flags.as_ref().map(|f| json!({ "completed": f.completed, "total": f.total })),
        "texts": group.texts.as_ref().map(|t| json!({
            "total": t.total,
            "values": t.values.iter().map(|v| json!({ "value": v.value, "count": v.count })).collect::<Vec<_>>(),
        })),
        "predicted": group.predicted.as_ref().map(|p| json!({
            "unit": p.unit,
            "count": p.error.count,
            "error": { "min": p.error.min, "median": p.error.median, "max": p.error.max },
            "signed_error": {
                "min": p.signed_error.min,
                "median": p.signed_error.median,
                "max": p.signed_error.max,
            },
        })),
    })
}

fn group_line(observation: &str, group: &GroupSummary) -> String {
    let mut parts = vec![group.key.clone(), format!("runs={}", group.runs)];
    if group.not_completed > 0 {
        parts.push(format!("not_completed={}", group.not_completed));
    }
    if let Some(number) = &group.number {
        let spread = &number.spread;
        parts.push(format!("n={}", spread.count));
        parts.push(format!("min={}", number_text(spread.min)));
        parts.push(format!("median={}", number_text(spread.median)));
        parts.push(format!("max={}", number_text(spread.max)));
        parts.push(format!("{} ({})", number.unit, better_text(number.better)));
    }
    if let Some(predicted) = &group.predicted {
        parts.push(format!("n={}", predicted.error.count));
        for (name, spread) in [
            ("error", &predicted.error),
            ("signed_error", &predicted.signed_error),
        ] {
            parts.push(format!("{name}_min={}", number_text(spread.min)));
            parts.push(format!("{name}_median={}", number_text(spread.median)));
            parts.push(format!("{name}_max={}", number_text(spread.max)));
        }
        parts.push(format!("% of predicted {}", predicted.unit));
    }
    if let Some(flags) = &group.flags {
        let label = if observation == COMPLETED {
            "completed"
        } else {
            "true"
        };
        parts.push(format!("{label}={}/{}", flags.completed, flags.total));
    }
    if let Some(texts) = &group.texts {
        parts.push(texts_text(texts));
    }
    format!("{}\n", parts.join("\t"))
}

/// The most texts the text output shows in a group (ADR j3at); `--json` has all of them.
const TEXTS_SHOWN: usize = 10;

/// A group's counted texts for people: `values="fault":3,"exited":1`, each text quoted as in JSON,
/// at most [`TEXTS_SHOWN`] of them, then `+N more`.
fn texts_text(texts: &ledgerbook::summary::TextSummary) -> String {
    let shown: Vec<String> = texts
        .values
        .iter()
        .take(TEXTS_SHOWN)
        .map(|v| format!("{}:{}", Json::String(v.value.clone()), v.count))
        .collect();
    let more = texts.values.len().saturating_sub(TEXTS_SHOWN);
    let tail = if more > 0 {
        format!(" +{more} more")
    } else {
        String::new()
    };
    format!("values={}{tail}", shown.join(","))
}

fn better_text(direction: Direction) -> &'static str {
    match direction {
        Direction::LowerIsBetter => "lower is better",
        Direction::HigherIsBetter => "higher is better",
        Direction::NoPreference => "no preference",
    }
}

/// A percent for people, signed and to one decimal: `+3.4%`, `-0.2%`.
pub fn percent_text(percent: f64) -> String {
    format!(
        "{}{}%",
        if percent >= 0.0 { "+" } else { "" },
        number_text((percent * 10.0).round() / 10.0)
    )
}

/// A number for people: at most three decimals, without trailing zeros. The stored value is kept as
/// it is; only the text rounds it. Three decimals is a microsecond for a time in milliseconds.
pub fn number_text(value: f64) -> String {
    let text = format!("{value:.3}");
    let trimmed = text.trim_end_matches('0').trim_end_matches('.');
    if trimmed == "-0" {
        "0".to_string()
    } else {
        trimmed.to_string()
    }
}

fn describe(observation: &Observation) -> String {
    let name = &observation.name;
    match &observation.value {
        Value::Number { value, unit, .. } => format!("{name}={} {unit}", number_text(*value)),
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

#[cfg(test)]
mod tests {
    use super::number_text;

    #[test]
    fn numbers_read_well_for_people() {
        assert_eq!(number_text(8944.0), "8944");
        assert_eq!(number_text(16.242_583_500_000_002), "16.243");
        assert_eq!(number_text(12.5), "12.5");
        assert_eq!(number_text(0.0001), "0");
        assert_eq!(number_text(-0.0001), "0");
        assert_eq!(number_text(-3.25), "-3.25");
    }
}
