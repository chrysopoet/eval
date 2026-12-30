//! Grid expansion, per-cell template resolution, and cell inspection methods on [`Spec`].

use std::collections::BTreeMap;

use ledgerbook::domain::{check_name, Conditions};
use serde_json::{json, Value as Json};

use crate::{
    BodySource, BodyTemplate, Cell, CellBody, CellRequest, CellSpec, Copies, Output, Spec,
    SpecError, Value, CELL, COPIES, MAX_CELLS, MAX_COPIES,
};

impl Spec {
    /// Every combination of grid values, in grid order. Each group must be a valid name, so a bad
    /// group is refused here and not at the first record.
    pub fn cells(&self) -> Result<Vec<Cell>, SpecError> {
        let count = self
            .grid
            .iter()
            .try_fold(1usize, |count, (_, values)| count.checked_mul(values.len()))
            .unwrap_or(usize::MAX);
        if count > MAX_CELLS {
            return Err(SpecError::TooLarge(count));
        }
        let mut cells = vec![Cell { params: Vec::new() }];
        for (name, values) in &self.grid {
            cells = cells
                .into_iter()
                .flat_map(|cell| {
                    values.iter().map(move |value| {
                        let mut params = cell.params.clone();
                        params.push((name.clone(), value.clone()));
                        Cell { params }
                    })
                })
                .collect();
        }
        for cell in &cells {
            if let Some(group) = self.group_for(cell)? {
                check_name(&group).map_err(|e| {
                    SpecError::Invalid(format!("group: {e}; set `group` in the spec"))
                })?;
            }
        }
        Ok(cells)
    }

    /// The cells a run takes, each with its place in grid order from 1 (the `cell` of its runs).
    /// With no names, every cell. Otherwise the cells whose name is one of them: a cell is named by
    /// its group, so a name takes every cell of that group. A name no cell has is refused, and the
    /// error lists the names there are.
    pub fn cells_named(&self, names: &[String]) -> Result<Vec<(usize, Cell)>, SpecError> {
        let cells = self.cells()?;
        let groups = cells
            .iter()
            .map(|cell| self.group_for(cell))
            .collect::<Result<Vec<_>, _>>()?;
        if let Some(missing) = names
            .iter()
            .find(|name| !groups.iter().flatten().any(|group| group == *name))
        {
            let mut known: Vec<String> = groups.iter().flatten().cloned().collect();
            known.sort();
            known.dedup();
            return Err(SpecError::NoSuchCell(missing.clone(), known));
        }
        Ok(cells
            .into_iter()
            .zip(groups)
            .enumerate()
            .filter(|(_, (_, group))| {
                names.is_empty() || group.as_ref().is_some_and(|group| names.contains(group))
            })
            .map(|(index, (cell, _))| (index + 1, cell))
            .collect())
    }

    /// The command for one cell, with its placeholders filled in, or `None` for a spec without a
    /// command, whose run is its service, its request and its predictions.
    pub fn command_for(&self, cell: &Cell) -> Result<Option<Vec<String>>, SpecError> {
        let own = self.cell_spec(cell).and_then(|c| c.command.as_ref());
        own.or(self.command.as_ref())
            .map(|command| command.iter().map(|argument| argument.fill(cell)).collect())
            .transpose()
    }

    /// The `[[cell]]` entry of a cell, when the spec has cells.
    fn cell_spec(&self, cell: &Cell) -> Option<&CellSpec> {
        let name = cell.value(CELL).ok()?.render();
        self.cell_specs.iter().find(|c| c.name == name)
    }

    /// The spec's `setup` command (ADR yufv): run once, before the first run, and not timed.
    pub fn setup(&self) -> Option<Vec<String>> {
        let empty = Cell { params: Vec::new() };
        self.setup
            .as_ref()
            .map(|argv| argv.iter().filter_map(|t| t.fill(&empty).ok()).collect())
    }

    /// The `prepare` command of one cell (ADR yufv): the cell's own, else the spec's. Run before
    /// every run, warm-up runs included, and not timed.
    pub fn prepare_for(&self, cell: &Cell) -> Result<Option<Vec<String>>, SpecError> {
        let own = self.cell_spec(cell).and_then(|c| c.prepare.as_ref());
        own.or(self.prepare.as_ref())
            .map(|argv| argv.iter().map(|t| t.fill(cell)).collect())
            .transpose()
    }

    /// The `cleanup` command of one cell (ADR yufv): run after every run, and not timed.
    pub fn cleanup_for(&self, cell: &Cell) -> Result<Option<Vec<String>>, SpecError> {
        self.cleanup
            .as_ref()
            .map(|argv| argv.iter().map(|t| t.fill(cell)).collect())
            .transpose()
    }

    /// The variables of one cell's command and steps (ADR yufv): the spec's `env`, then the cell's,
    /// which wins; placeholders filled in. In name order.
    pub fn env_for(&self, cell: &Cell) -> Result<Vec<(String, String)>, SpecError> {
        let mut env: BTreeMap<String, String> = BTreeMap::new();
        for (name, value) in &self.env {
            env.insert(name.clone(), value.fill(cell)?);
        }
        if let Some(own) = self.cell_spec(cell) {
            for (name, value) in &own.env {
                env.insert(name.clone(), value.fill(cell)?);
            }
        }
        Ok(env.into_iter().collect())
    }

    /// Fixed (placeholder-free) top-level `[env]` entries passed to `setup`, which runs once for
    /// the spec before any grid cell. Entries that depend on grid parameters are omitted.
    pub fn setup_env(&self) -> Vec<(String, String)> {
        self.env
            .iter()
            .filter_map(|(name, value)| value.fixed().map(|fixed| (name.clone(), fixed)))
            .collect()
    }

    /// The spec's request for one cell, with the placeholders of its body or of its body's path
    /// filled in, when the spec has one.
    pub fn request_for(&self, cell: &Cell) -> Result<Option<CellRequest>, SpecError> {
        let Some(http) = &self.http else {
            return Ok(None);
        };
        let body = match &http.body {
            Some(body) => Some(CellBody {
                content_type: http.content_type.clone(),
                source: match body {
                    BodyTemplate::Text(text) => BodySource::Text(text.fill(cell)?),
                    BodyTemplate::File(path) => BodySource::File(path.fill(cell)?),
                },
            }),
            None => None,
        };
        Ok(Some(CellRequest {
            method: http.method,
            url: http.url.clone(),
            body,
        }))
    }

    /// Whether the spec has a command (top-level or on any `[[cell]]`). Without one, a run is its
    /// service, its request and its predictions.
    pub fn has_command(&self) -> bool {
        self.command.is_some() || self.cell_specs.iter().any(|c| c.command.is_some())
    }

    /// The service command for one cell, with its placeholders filled in, when the spec has a service.
    pub fn service_command_for(&self, cell: &Cell) -> Result<Option<Vec<String>>, SpecError> {
        self.service
            .as_ref()
            .map(|service| service.command.iter().map(|a| a.fill(cell)).collect())
            .transpose()
    }

    /// Resolve the template, falling back to grid values or the measurement name
    /// for a cell with no parameters. Keep the optional return for existing callers.
    pub fn group_for(&self, cell: &Cell) -> Result<Option<String>, SpecError> {
        match &self.group {
            Some(group) => Ok(Some(group.fill(cell)?)),
            None if cell.params.is_empty() => Ok(Some(self.measurement.clone())),
            None => Ok(Some(default_group(cell))),
        }
    }

    /// The conditions of the runs of one cell: the spec's own, and the cell's grid values.
    pub fn conditions_for(&self, cell: &Cell) -> Conditions {
        let mut conditions = self.conditions.clone();
        if let Some(Copies::Fixed(copies)) = self.copies {
            conditions.insert(COPIES.to_string(), copies.to_string());
        }
        for (name, value) in &cell.params {
            conditions.insert(name.clone(), value.render());
        }
        if let Some(own) = self.cell_spec(cell) {
            conditions.extend(own.conditions.clone());
        }
        conditions
    }

    /// Whether the command prints one run on each line (ADR dz8c).
    pub fn has_lines(&self) -> bool {
        self.output == Output::Lines
    }

    /// Whether the command's standard output is read: not with `output = "none"` (ADR dz8c).
    pub fn reads_output(&self) -> bool {
        self.output != Output::None
    }

    /// Whether each run of the spec starts copies of its command at once (ADR dz8c).
    pub fn has_copies(&self) -> bool {
        self.copies.is_some()
    }

    /// How many copies of the command each run of one cell starts at once, or `None` when the spec
    /// names no copies and a run starts the command once (ADR dz8c).
    pub fn copies_for(&self, cell: &Cell) -> Result<Option<u32>, SpecError> {
        match self.copies {
            None => Ok(None),
            Some(Copies::Fixed(copies)) => Ok(Some(copies)),
            Some(Copies::Grid) => copies_value(cell.value(COPIES)?).map(Some),
        }
    }

    /// The JSON form of the spec's grid cells, for `spec check`.
    pub fn describe(&self, cell: &Cell) -> Result<Json, SpecError> {
        Ok(json!({
            "params": cell.params.iter().map(|(k, v)| (k.clone(), json!(v.render()))).collect::<serde_json::Map<String, Json>>(),
            "group": self.group_for(cell)?,
            "command": self.command_for(cell)?,
            "service": self.service_command_for(cell)?,
            "copies": self.copies_for(cell)?,
            "prepare": self.prepare_for(cell)?,
            "cleanup": self.cleanup_for(cell)?,
            "env": self.env_for(cell)?.into_iter().map(|(k, v)| (k, json!(v))).collect::<serde_json::Map<String, Json>>(),
            "predictions": self
                .predictions
                .iter()
                .map(|p| Ok((p.name.clone(), json!(p.command_for(cell)?))))
                .collect::<Result<serde_json::Map<String, Json>, SpecError>>()?,
        }))
    }
}

/// The number of copies a value names: a whole number from 1 to [`MAX_COPIES`].
pub(crate) fn copies_value(value: &Value) -> Result<u32, SpecError> {
    match value {
        Value::Int(number) => u32::try_from(*number)
            .ok()
            .filter(|copies| (1..=MAX_COPIES).contains(copies))
            .ok_or_else(|| {
                SpecError::Invalid(format!(
                    "copies = {number} is out of range; it must be a whole number from 1 to {MAX_COPIES}"
                ))
            }),
        other => Err(SpecError::Invalid(format!(
            "copies '{}' must be a whole number from 1 to {MAX_COPIES}",
            other.render()
        ))),
    }
}

/// The group of a cell that the spec does not name: its grid values joined by `_`.
fn default_group(cell: &Cell) -> String {
    cell.params
        .iter()
        .map(|(_, value)| value.render())
        .collect::<Vec<_>>()
        .join("_")
}
