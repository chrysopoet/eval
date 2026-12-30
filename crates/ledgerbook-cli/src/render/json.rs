//! JSON renderers for every CLI command.
//! The JSON shapes are part of ledgerbook's interface: a change that breaks one is a breaking change.

use std::collections::BTreeSet;
use std::path::Path;

use ledgerbook::domain::{Run, RunId};
use ledgerbook::overview::MeasurementOverview;
use ledgerbook::store::ScanStats;
use ledgerbook::summary::{FlagComparison, GroupComparison, GroupSummary, Side, SpreadComparison};
use ledgerbook::workflow::ReportRow;
use ledgerbook_json::{self as run_json, direction_name, kind_name};
use ledgerbook_runner::RecordedRun;
use serde_json::{json, Value as Json};

use super::{CheckedSpec, Rule};

pub fn store_info(source: &str, workspace: Option<&str>, path: &Path) -> Json {
    json!({
        "source": source,
        "workspace": workspace,
        "path": path.display().to_string(),
        "exists": path.is_file(),
    })
}

pub fn recorded(id: RunId) -> Json {
    json!({ "id": id.0 })
}

pub fn migration_preview(preview: &ledgerbook_sqlite::MigrationPreview) -> Json {
    json!({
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
    })
}

pub fn migration_report(report: &ledgerbook_sqlite::MigrationReport) -> Json {
    json!({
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
    })
}

/// A run's JSON with its tags (ADR yufv).
fn with_tags(run: &Run, tags: &BTreeSet<String>) -> Json {
    let mut value = run_json::run_to_json(run);
    value["tags"] = json!(tags.iter().collect::<Vec<_>>());
    value
}

pub fn runs(runs: &[Run], tags: Option<&[BTreeSet<String>]>, stats: ScanStats) -> Json {
    let all: Vec<Json> = match tags {
        Some(tags) => runs
            .iter()
            .zip(tags)
            .map(|(run, tags)| with_tags(run, tags))
            .collect(),
        None => Vec::new(),
    };
    json!({
        "runs": all,
        "truncated": stats.truncated,
        "scanned": stats.scanned,
        "matched": stats.matched
    })
}

pub fn run(run: &Run, tags: &BTreeSet<String>) -> Json {
    with_tags(run, tags)
}

pub fn summary(measurement: &str, summaries: &[(String, Vec<GroupSummary>)]) -> Json {
    let all: Vec<Json> = summaries
        .iter()
        .map(|(observation, groups)| {
            json!({
                "observation": observation,
                "groups": groups.iter().map(group_json).collect::<Vec<_>>(),
            })
        })
        .collect();
    json!({ "measurement": measurement, "summaries": all })
}

pub fn summary_required(
    out: &mut Json,
    passed: Option<&ledgerbook::summary::CompletedCheck>,
    one_value: Option<&ledgerbook::summary::OneValueCheck>,
    median_at_most: &[ledgerbook::summary::MedianBoundCheck],
) {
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
    out["required"] = if passed.is_none() && one_value.is_none() && median_at_most.is_empty() {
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

pub fn measurements(all: &[MeasurementOverview], compact: bool) -> Json {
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
                        "id": b.id,
                        "first_recorded_ms": b.first_recorded_ms,
                        "runs": b.runs
                    }))
                    .collect::<Vec<_>>());
            }
            item
        })
        .collect();
    json!({ "measurements": json_all })
}

pub fn comparison(
    observation: &str,
    a: &GroupSummary,
    b: &GroupSummary,
    compared: &GroupComparison,
) -> Json {
    let key = |side: Side| match side {
        Side::A => a.key.as_str(),
        Side::B => b.key.as_str(),
    };
    let mut json = match compared {
        GroupComparison::Spread(compared) => spread_comparison(a, compared, key),
        GroupComparison::Flags(compared) => flag_comparison(compared, key),
    };
    json["required"] = Json::Null;
    json["observation"] = json!(observation);
    json["a"] = group_json(a);
    json["b"] = group_json(b);
    json
}

pub fn paired(
    observation: &str,
    key: &str,
    a: &str,
    b: &str,
    analysis: &ledgerbook::pairing::Analysis,
    coverage: bool,
) -> Json {
    let paired = &analysis.test;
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
    json
}

pub fn required(out: &mut Json, rule: Rule, group: &str, met: bool, tolerance: Option<f64>) {
    let (name, _) = rule.name();
    out["required"] = json!({
        "group": group,
        "rule": name,
        "met": met,
        "tolerance_percent": tolerance,
    });
}

fn spread_comparison<'a>(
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

fn flag_comparison<'a>(compared: &FlagComparison, key: impl Fn(Side) -> &'a str) -> Json {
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

pub(crate) fn spec_checked(checked: CheckedSpec<'_>) -> Json {
    let spec = checked.spec;
    let cells: Vec<Json> = checked
        .cells
        .into_iter()
        .map(|(position, mut cell)| {
            cell["cell"] = json!(position);
            cell
        })
        .collect();
    json!({
        "measurement": spec.measurement,
        "warmup": spec.warmup,
        "repeat": spec.repeat,
        "output": spec.output.name(),
        "execution": {
            "working_directory": checked.cwd.display().to_string(),
            "spec_sha256": checked.hash,
            "order": checked.order,
            "timeout_ms": spec.timeout.as_millis(),
            "warmups": checked.warmups,
            "recorded_executions": checked.executions,
            "setup_once": spec.setup().is_some(),
            "service": checked.service,
            "http": spec.http.is_some(),
            "group_matches": checked.groups,
        },
        "recorded_runs": checked.recorded,
        "cells": cells,
    })
}

pub fn spec_run(recorded: &[RecordedRun], batch: &str) -> Json {
    let completed = recorded.iter().filter(|run| run.completed).count();
    let not_completed = recorded.len() - completed;
    let runs: Vec<Json> = recorded
        .iter()
        .map(|run| json!({ "id": run.id.0, "cell": run.cell, "completed": run.completed }))
        .collect();
    json!({
        "runs": runs,
        "completed": completed,
        "not_completed": not_completed,
        "batch": batch,
        "progress_tail": []
    })
}

pub fn report(observation: &str, baseline: Option<&str>, rows: &[ReportRow]) -> Json {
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
    json!({ "observation": observation, "baseline": baseline, "rows": json_rows })
}

pub fn tagged(tag: &str, removed: bool, runs: usize, changed: usize) -> Json {
    json!({ "tag": tag, "removed": removed, "runs": runs, "changed": changed })
}

pub fn removed(count: usize) -> Json {
    json!({ "removed": count })
}

pub fn job(job: &crate::jobs::Job) -> Json {
    job.json()
}

pub fn jobs(jobs: &[crate::jobs::Job], truncated: bool) -> Json {
    json!({
        "jobs": jobs.iter().map(crate::jobs::Job::json).collect::<Vec<_>>(),
        "truncated": truncated,
    })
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
