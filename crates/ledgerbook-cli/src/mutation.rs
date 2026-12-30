//! Preview on a read snapshot. Re-resolve the same request under a SQLite write transaction.
use crate::cmd::{batch_locations, confirmed, filter_from, inspection_file, resolve_batch};
use crate::error::CliError;
use crate::render::{self, Answer};
use crate::{CommonNarrowArgs, FilterArgs};
use ledgerbook::domain::RunId;
use ledgerbook::store::{ReadStore, RunStore};
use ledgerbook_sqlite::SqliteStore;
use serde_json::{json, Value};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

#[derive(clap::Args)]
pub struct Scope {
    /// Explicit run IDs, combined with the selected batch and deduplicated.
    #[arg(value_name = "RUN")]
    ids: Vec<i64>,
    /// Batch ID or last, resolved for this measurement.
    #[arg(long)]
    batch: Option<String>,
    /// Limit both explicit IDs and batch selection. An ID outside this measurement is refused.
    #[arg(long)]
    measurement: Option<String>,
    /// Inspect the selection without changing the store.
    #[arg(long, conflicts_with = "expect")]
    dry_run: bool,
    /// Require the same operation and selection as a saved --json --dry-run result.
    #[arg(long, value_name = "FILE")]
    expect: Option<PathBuf>,
}

pub enum Action {
    Tag(String, bool),
    Remove { yes: bool, unattended: bool },
}

impl Scope {
    fn selection(
        &self,
        store: &impl ReadStore,
        path: &Path,
        db_override: bool,
        action: &Action,
    ) -> Result<(Vec<RunId>, Value), CliError> {
        let filter = resolve_batch(
            store,
            FilterArgs {
                measurement: self.measurement.clone(),
                groups: Vec::new(),
                narrow: CommonNarrowArgs {
                    batch: self.batch.clone(),
                    ..CommonNarrowArgs::default()
                },
            },
        )?;
        let mut ids: BTreeSet<_> = self.ids.iter().copied().map(RunId).collect();
        let mut measurements = BTreeSet::new();
        for id in &ids {
            let name = store.get(*id)?.data.measurement;
            if self.measurement.as_ref().is_some_and(|m| *m != name) {
                return Err(CliError::Usage(format!(
                    "run {} is outside --measurement",
                    id.0
                )));
            }
            measurements.insert(name);
        }
        if let Some(batch_id) = filter.narrow.batch.as_deref() {
            let runs = store.list(&filter_from(&filter)?)?;
            if runs.is_empty() {
                if self.batch.as_deref() != Some("last") {
                    let places = if !db_override {
                        batch_locations(path, batch_id)
                    } else {
                        Vec::new()
                    };
                    return Err(CliError::BatchMissing(batch_id.into(), places));
                }
                return Err(CliError::NoBatch);
            }
            for run in runs {
                ids.insert(run.id);
                measurements.insert(run.data.measurement);
            }
        }
        if ids.is_empty() {
            return Err(CliError::Usage(
                "name the runs: their ids, or --batch".into(),
            ));
        }
        let (operation, tag) = match action {
            Action::Tag(tag, remove) => (if *remove { "untag" } else { "tag" }, Some(tag)),
            Action::Remove { .. } => ("rm", None),
        };
        let document = json!({"operation":operation,"tag":tag,"store":path,"batch":filter.narrow.batch,
            "measurement":self.measurement,"measurements":measurements,"count":ids.len(),"ids":ids.iter().map(|id|id.0).collect::<Vec<_>>()});
        Ok((ids.into_iter().collect(), document))
    }

    pub fn execute(
        self,
        db: Option<&Path>,
        action: Action,
        as_json: bool,
    ) -> Result<Answer, CliError> {
        let (file, _hold) = inspection_file(db)?;
        // Inspect before canonicalize so a missing --db reports store_unreachable instead of io.
        let inspected = SqliteStore::inspect(&file)?;
        let path = std::fs::canonicalize(&file).map_err(|e| {
            CliError::io(
                format!("could not resolve store path {}", file.display()),
                e,
            )
        })?;
        let (ids, preview) = self.selection(&inspected, &path, db.is_some(), &action)?;
        drop(inspected);
        if self.dry_run {
            if as_json {
                return Ok(Answer::Json(preview));
            }
            let op = preview["operation"].as_str().unwrap_or("mutation");
            let batch = preview["batch"].as_str().unwrap_or("-");
            let measurements = preview["measurements"]
                .as_array()
                .map(|arr| {
                    arr.iter()
                        .filter_map(Value::as_str)
                        .collect::<Vec<_>>()
                        .join(", ")
                })
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| "-".into());
            let ids_text = ids
                .iter()
                .map(|id| id.0.to_string())
                .collect::<Vec<_>>()
                .join(", ");
            let tag_suffix = preview["tag"]
                .as_str()
                .map(|t| format!(" tag={t}"))
                .unwrap_or_default();
            return Ok(Answer::Text(format!(
                "{op} {} runs in {} batch={batch} measurements={measurements} ids={ids_text}{tag_suffix}\n",
                ids.len(),
                path.display()
            )));
        }
        let stale =
            || CliError::Usage("selection changed. Review a new --dry-run before retrying".into());
        if let Some(expected) = &self.expect {
            let bytes = std::fs::read(expected).map_err(|e| {
                CliError::io(
                    format!("could not read --expect file {}", expected.display()),
                    e,
                )
            })?;
            let saved: Value = serde_json::from_slice(&bytes)
                .map_err(|_| CliError::Usage("expected a JSON dry run".into()))?;
            if saved != preview {
                return Err(stale());
            }
        }
        if let Action::Remove {
            yes: false,
            unattended,
        } = action
        {
            if unattended || !confirmed(ids.len())? {
                return Err(CliError::NotConfirmed);
            }
        }
        SqliteStore::open(&path)?.reviewed_write(|store| {
            if self.selection(store, &path, db.is_some(), &action)?.1 != preview {
                return Err(stale());
            }
            match action {
                Action::Tag(tag, remove) => {
                    let changed = if remove {
                        store.untag(&ids, &tag)?
                    } else {
                        store.tag(&ids, &tag)?
                    };
                    Ok(render::tagged(&tag, remove, ids.len(), changed, as_json))
                }
                Action::Remove { .. } => Ok(render::removed(store.delete(&ids)?, as_json)),
            }
        })
    }
}
