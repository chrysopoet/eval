//! Human-readable text renderers for every CLI command.

use std::collections::BTreeSet;
use std::fmt::Write;
use std::path::Path;

use ledgerbook::domain::{Direction, Observation, Run, RunId, Value, COMPLETED};
use ledgerbook::overview::MeasurementOverview;
use ledgerbook::summary::{
    FlagComparison, GroupComparison, GroupSummary, Side, SpreadComparison, SIGNIFICANCE,
};
use ledgerbook::workflow::{utc, ReportRow, BATCH};
use ledgerbook_json::kind_name;
use ledgerbook_runner::RecordedRun;
use ledgerbook_spec::Output;
use serde_json::Value as Json;

use super::{CheckedSpec, Rule};

pub fn store_info(source: &str, workspace: Option<&str>, path: &Path) -> String {
    format!("{source} {} {}\n", workspace.unwrap_or("-"), path.display())
}

pub fn recorded(id: RunId) -> String {
    format!("recorded run {}\n", id.0)
}

pub fn migration_preview(preview: &ledgerbook_sqlite::MigrationPreview) -> String {
    if preview.needs_migration {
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
    }
}

pub fn migration_report(report: &ledgerbook_sqlite::MigrationReport) -> String {
    if report.migrated {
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
    }
}

pub fn runs(runs: &[Run]) -> String {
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
    text
}

pub fn run(run: &Run, tags: &BTreeSet<String>) -> String {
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
    text
}

pub fn summary(summaries: &[(String, Vec<GroupSummary>)]) -> String {
    let mut text = String::new();
    for (observation, groups) in summaries.iter().filter(|(_, groups)| !groups.is_empty()) {
        let _ = writeln!(text, "{observation}");
        for group in groups {
            let _ = write!(text, "  {}", group_line(observation, group));
        }
    }
    text
}

pub fn summary_required(
    text: &mut String,
    passed: Option<&ledgerbook::summary::CompletedCheck>,
    one_value: Option<&ledgerbook::summary::OneValueCheck>,
    median_at_most: &[ledgerbook::summary::MedianBoundCheck],
) {
    let word = |met: bool| if met { "met" } else { "not met" };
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

pub fn measurements(all: &[MeasurementOverview], compact: bool) -> String {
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
    text
}

pub fn comparison(
    observation: &str,
    a: &GroupSummary,
    b: &GroupSummary,
    compared: &GroupComparison,
) -> String {
    let key = |side: Side| match side {
        Side::A => a.key.as_str(),
        Side::B => b.key.as_str(),
    };
    let mut text = String::new();
    let _ = write!(
        text,
        "{}{}",
        group_line(observation, a),
        group_line(observation, b)
    );
    match compared {
        GroupComparison::Spread(compared) => spread_comparison(&mut text, a, compared, key),
        GroupComparison::Flags(compared) => flag_comparison(&mut text, compared, key),
    }
    text
}

pub fn paired(key: &str, a: &str, b: &str, analysis: &ledgerbook::pairing::Analysis) -> String {
    let paired = &analysis.test;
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
    text
}

pub fn required(text: &mut String, rule: Rule, group: &str, met: bool, tolerance: Option<f64>) {
    let (_, words) = rule.name();
    let within = tolerance
        .map(|percent| format!(" within {} %", number_text(percent)))
        .unwrap_or_default();
    let _ = writeln!(
        text,
        "required: {group} {words}{within}: {}",
        if met { "met" } else { "not met" }
    );
}

fn spread_comparison<'a>(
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

fn flag_comparison<'a>(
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

pub(crate) fn spec_checked(checked: &CheckedSpec<'_>) -> String {
    let spec = checked.spec;
    let what = match spec.output {
        Output::One => "recorded runs",
        Output::Lines => "recorded executions, one run for each line they print,",
        Output::None => "recorded runs, with only what the runner measures,",
    };
    let group_matches_text = if checked.groups.is_empty() {
        "none".to_string()
    } else {
        checked
            .groups
            .iter()
            .map(|(k, v)| format!("{k}={v}"))
            .collect::<Vec<_>>()
            .join(", ")
    };
    let mut text = format!(
        "{}: {} cells, {} warm-up and {} {what} each\n",
        spec.measurement,
        checked.cells.len(),
        spec.warmup,
        spec.repeat
    );
    let _ = writeln!(
        text,
        "cwd={} spec_sha256={} order={} timeout_ms={} warmups={} recorded_executions={}",
        checked.cwd.display(),
        checked.hash,
        checked.order,
        spec.timeout.as_millis(),
        checked.warmups,
        checked.executions
    );
    let _ = writeln!(
        text,
        "setup_once={} service={} http={} group_matches={group_matches_text}",
        spec.setup().is_some(),
        checked.service.as_deref().unwrap_or("none"),
        spec.http.is_some()
    );
    for (position, cell) in &checked.cells {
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
    text
}

pub fn spec_run(recorded: &[RecordedRun], batch: &str) -> String {
    let completed = recorded.iter().filter(|run| run.completed).count();
    let not_completed = recorded.len() - completed;
    format!(
        "recorded {} runs: {completed} completed, {not_completed} not completed, batch {batch}\n",
        recorded.len()
    )
}

pub(crate) struct NumericReportCell {
    pub key: String,
    pub n: usize,
    pub median: String,
    pub range: String,
    pub unit: String,
    pub against: String,
    pub drift: String,
}

pub(crate) fn numeric_report_cell(row: &ReportRow, baseline: Option<&str>) -> NumericReportCell {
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
    NumericReportCell {
        key: row.summary.key.clone(),
        n,
        median,
        range,
        unit,
        against,
        drift,
    }
}

pub fn report(rows: &[ReportRow], baseline: Option<&str>) -> String {
    if rows.iter().any(|r| r.summary.texts.is_some()) {
        return text_report(rows, baseline);
    }
    let mut text = String::new();
    for row in rows {
        let cell = numeric_report_cell(row, baseline);
        let mut line = format!(
            "{}\tn={}\tmedian={}\trange={}\t{}",
            cell.key, cell.n, cell.median, cell.range, cell.unit
        );
        if baseline.is_some() {
            line.push('\t');
            line.push_str(&cell.against);
        }
        if !cell.drift.is_empty() {
            line.push('\t');
            line.push_str(&cell.drift);
        }
        let _ = writeln!(text, "{line}");
    }
    text
}

fn text_report(rows: &[ReportRow], baseline: Option<&str>) -> String {
    let mut text = String::new();
    let base = rows
        .iter()
        .find(|r| Some(r.summary.key.as_str()) == baseline);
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
        let _ = write!(text, "{key}\tn={n}\tmissing={missing}\t{values}");
        if let Some(label) = against {
            let _ = write!(text, "\t{label}");
        }
        text.push('\n');
    }
    text
}

pub fn tagged(tag: &str, removed: bool, runs: usize, changed: usize) -> String {
    let verb = if removed { "taken off" } else { "put on" };
    format!("tag {tag} {verb} {changed} of {runs} runs\n")
}

pub fn removed(count: usize) -> String {
    format!("removed {count} runs\n")
}

pub fn job_started(job: &crate::jobs::Job) -> String {
    format!(
        "started job {}; its output is in {}; follow it with `ledgerbook status {}`\n",
        job.id,
        job.log.display(),
        job.id
    )
}

pub fn job(job: &crate::jobs::Job) -> String {
    job_line(job)
}

pub fn jobs(jobs: &[crate::jobs::Job]) -> String {
    jobs.iter().map(job_line).collect()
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
pub(crate) fn texts_text(texts: &ledgerbook::summary::TextSummary) -> String {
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

/// An instant for a table: UTC to the second, `2026-12-06T15:19:36Z`.
fn time_text(ms: i64) -> String {
    let full = utc(ms).to_string();
    // `2026-12-06T15:19:36.310Z` without its milliseconds.
    format!("{}Z", &full[..full.len() - 5])
}

/// A p-value for people: three decimals, or two significant digits below 0.001.
pub fn p_text(p: f64) -> String {
    if p != 0.0 && p < 0.001 {
        format!("{p:.1e}")
    } else {
        format!("{p:.3}")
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
