//! Describe the same rows the analysis reads, including absent evidence and scan diagnostics.
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write;

use crate::cmd::filter_from;
use crate::error::CliError;
use crate::render::Answer;
use crate::FilterArgs;
use ledgerbook::domain::{Run, Value, COMPLETED};
use ledgerbook::store::ScanStats;
use serde_json::json;

#[derive(Default)]
struct GroupCounts {
    selected: usize,
    completed: usize,
    failed: usize,
    present_all: BTreeMap<String, usize>,
    present_usable: BTreeMap<String, usize>,
}

/// Streaming accumulator for `--selection` and `--require-coverage` evidence counts.
pub struct SelectionScan {
    include_failed: bool,
    selected: usize,
    groups: BTreeMap<String, GroupCounts>,
}

impl SelectionScan {
    pub fn new(include_failed: bool) -> Self {
        Self {
            include_failed,
            selected: 0,
            groups: BTreeMap::new(),
        }
    }

    pub fn from_runs(runs: &[Run], include_failed: bool) -> Self {
        let mut scan = Self::new(include_failed);
        for run in runs {
            scan.add(run);
        }
        scan
    }

    pub fn add(&mut self, run: &Run) {
        self.selected += 1;
        let key = run.group_key();
        let entry = if let Some(entry) = self.groups.get_mut(key.as_ref()) {
            entry
        } else {
            self.groups.entry(key.into_owned()).or_default()
        };
        entry.selected += 1;
        let failed = run.is_failed();
        let completed = run
            .data
            .observations
            .iter()
            .any(|o| o.name == COMPLETED && o.value == Value::Flag(true));
        if completed {
            entry.completed += 1;
        }
        if failed {
            entry.failed += 1;
        }
        for obs in &run.data.observations {
            if let Some(count) = entry.present_all.get_mut(&obs.name) {
                *count += 1;
            } else {
                entry.present_all.insert(obs.name.clone(), 1);
            }
            if self.include_failed || obs.name == COMPLETED || !failed {
                if let Some(count) = entry.present_usable.get_mut(&obs.name) {
                    *count += 1;
                } else {
                    entry.present_usable.insert(obs.name.clone(), 1);
                }
            }
        }
    }

    pub fn attach(
        &self,
        filter_args: &FilterArgs,
        stats: ScanStats,
        answer: &mut Answer,
        observations: &[String],
        expected: &[String],
        required: &[String],
    ) -> Result<bool, CliError> {
        let filter = filter_from(filter_args)?;
        let mut group_names: BTreeSet<&str> = self.groups.keys().map(String::as_str).collect();
        for group in expected {
            group_names.insert(group.as_str());
        }
        let names: BTreeSet<_> = observations.iter().chain(required).collect();
        let strict = !required.is_empty();
        let mut met = !group_names.is_empty();
        let batch = filter.conditions.get(ledgerbook::workflow::BATCH);
        let group_text = if filter_args.groups.is_empty() {
            filter.group.as_deref().unwrap_or("-").to_string()
        } else {
            filter_args.groups.join(", ")
        };
        let cond_text = if filter.conditions.is_empty() {
            "none".to_string()
        } else {
            filter
                .conditions
                .iter()
                .map(|(k, v)| format!("{k}={v}"))
                .collect::<Vec<_>>()
                .join(", ")
        };
        let tags_text = if filter.without_tags.is_empty() {
            "none".to_string()
        } else {
            filter.without_tags.join(", ")
        };
        let mut rows = Vec::new();
        if let Answer::Text(text) = answer {
            let _ = writeln!(
                text,
                "selection: {} batch={} scanned={} matched={} selected={} truncated={} include_failed={} group={} conditions={} without_tags={}",
                filter.measurement.as_deref().unwrap_or_default(),
                batch.map_or("any", String::as_str),
                stats.scanned,
                stats.matched,
                self.selected,
                stats.truncated,
                self.include_failed,
                group_text,
                cond_text,
                tags_text
            );
        }
        for group in &group_names {
            let counts = self.groups.get(*group);
            let selected = counts.map_or(0, |c| c.selected);
            let completed = counts.map_or(0, |c| c.completed);
            let failed = counts.map_or(0, |c| c.failed);
            let unreported = selected - completed - failed;
            for &name in &names {
                let present = counts
                    .and_then(|c| c.present_all.get(name))
                    .copied()
                    .unwrap_or(0);
                let missing = selected - present;
                let usable = counts
                    .and_then(|c| c.present_usable.get(name))
                    .copied()
                    .unwrap_or(0);
                if required.contains(name) {
                    met &= selected > 0 && completed == selected && missing == 0;
                }
                match answer {
                    Answer::Text(text) => {
                        let _ = writeln!(
                            text,
                            "  {group} {name} selected={selected} completed={completed} failed={failed} unreported={unreported} missing={missing} usable={usable}"
                        );
                    }
                    Answer::Json(_) => {
                        rows.push(json!({
                            "group": group,
                            "observation": name,
                            "selected": selected,
                            "completed": completed,
                            "failed": failed,
                            "unreported": unreported,
                            "missing": missing,
                            "usable": usable
                        }));
                    }
                }
            }
        }
        match answer {
            Answer::Text(text) => {
                if strict {
                    let _ = writeln!(text, "coverage met={met}");
                }
            }
            Answer::Json(json) => {
                json["selection"] = json!({
                    "decisions": [],
                    "measurement": filter.measurement,
                    "batch": batch,
                    "group": filter.group,
                    "conditions": filter.conditions,
                    "without_tags": filter.without_tags,
                    "include_failed": self.include_failed,
                    "scanned": stats.scanned,
                    "matched": stats.matched,
                    "truncated": stats.truncated,
                    "selected": self.selected,
                    "groups": group_names.into_iter().collect::<Vec<_>>(),
                    "coverage": rows,
                    "expected_groups": expected,
                    "required_observations": required,
                    "met": strict.then_some(met)
                });
            }
        }
        Ok(!strict || met)
    }
}
