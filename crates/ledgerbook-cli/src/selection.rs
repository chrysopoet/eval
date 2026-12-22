//! Describe the same rows the analysis reads, including absent evidence.
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write;

use crate::{filter_from, Answer, CliError, FilterArgs};
use ledgerbook::domain::{Run, Value};
use serde_json::json;

pub struct Selection<'a> {
    pub filter: &'a FilterArgs,
    pub runs: &'a [Run],
    pub include_failed: bool,
}

impl Selection<'_> {
    pub fn attach(
        &self,
        answer: &mut Answer,
        observations: &[String],
        expected: &[String],
        required: &[String],
    ) -> Result<bool, CliError> {
        let filter = filter_from(self.filter)?;
        let mut groups: BTreeMap<String, Vec<&Run>> = BTreeMap::new();
        for group in expected {
            groups.entry(group.clone()).or_default();
        }
        for run in self.runs {
            let group = run
                .data
                .group
                .clone()
                .unwrap_or_else(|| format!("run {}", run.id.0));
            groups.entry(group).or_default().push(run);
        }
        let names: BTreeSet<_> = observations.iter().chain(required).collect();
        let strict = !required.is_empty();
        let mut met = !groups.is_empty();
        let mut rows = Vec::new();
        let batch = filter.conditions.get(ledgerbook::workflow::BATCH);
        let _ = writeln!(answer.text, "selection: {} batch={} selected={} include_failed={} group={:?} conditions={:?} without_tags={:?}",
            filter.measurement.as_deref().unwrap_or_default(), batch.map_or("any",String::as_str),self.runs.len(),self.include_failed,filter.group, filter.conditions,filter.without_tags);
        for (group, runs) in &groups {
            let selected = runs.len();
            let completed = runs
                .iter()
                .filter(|r| {
                    r.data
                        .observations
                        .iter()
                        .any(|o| o.name == "completed" && o.value == Value::Flag(true))
                })
                .count();
            let failed = runs
                .iter()
                .filter(|r| {
                    r.data
                        .observations
                        .iter()
                        .any(|o| o.name == "completed" && o.value == Value::Flag(false))
                })
                .count();
            let unreported = selected - completed - failed;
            for &name in &names {
                let mut missing = 0;
                let mut usable = 0;
                for run in runs {
                    let values = &run.data.observations;
                    if !values.iter().any(|o| &o.name == name) {
                        missing += 1;
                    } else if self.include_failed
                        || name == "completed"
                        || !values
                            .iter()
                            .any(|o| o.name == "completed" && o.value == Value::Flag(false))
                    {
                        usable += 1;
                    }
                }
                if required.contains(name) {
                    met &= selected > 0 && completed == selected && missing == 0;
                }
                let _ = writeln!(answer.text,"  {group} {name} selected={selected} completed={completed} failed={failed} unreported={unreported} missing={missing} usable={usable}");
                rows.push(json!({"group":group,"observation":name,"selected":selected,"completed":completed,"failed":failed,"unreported":unreported,"missing":missing,"usable":usable}));
            }
        }
        if strict {
            let _ = writeln!(answer.text, "coverage met={met}");
        }
        answer.json["selection"] = json!({
            "decisions":[], "measurement":filter.measurement,"batch":batch,"group":filter.group,"conditions":filter.conditions,
            "without_tags":filter.without_tags,"include_failed":self.include_failed,"selected":self.runs.len(),
            "groups":groups.keys().collect::<Vec<_>>(),"coverage":rows,"expected_groups":expected,
            "required_observations":required,"met":strict.then_some(met)
        });
        Ok(!strict || met)
    }
}
