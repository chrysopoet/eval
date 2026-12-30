//! Spec parsing and multi-error semantic validation with a single condition-ownership table.

use std::collections::BTreeMap;

use ledgerbook::domain::check_name;

use crate::grid::copies_value;
use crate::observe::observe_entries;
use crate::raw::{Raw, RawHttpField, RawOrder, RawPrediction};
use crate::template::{
    check_url, env_entries_in, is_header_value, is_pointer, parse_timeout, template_in,
    templates_in, Template,
};
use crate::{
    BodyTemplate, Cell, CellSpec, Copies, HttpSpec, Lifetime, Method, Output, PredictionSpec,
    ServiceSpec, Spec, SpecError, SpecOrder, Value, CELL, COPIES, DEFAULT_CONTENT_TYPE,
    DIGEST_SUFFIX, PREDICTION_CONDITION, RESERVED_CONDITIONS, VERSION,
};

/// Collects validation errors across all sections of a spec so callers see every issue at once.
#[derive(Default)]
struct Errors(Vec<SpecError>);

impl Errors {
    fn push(&mut self, error: SpecError) {
        self.0.push(error);
    }

    fn invalid(&mut self, detail: impl Into<String>) {
        self.0.push(SpecError::Invalid(detail.into()));
    }

    fn collect<T>(&mut self, result: Result<T, SpecError>) -> Option<T> {
        match result {
            Ok(value) => Some(value),
            Err(error) => {
                self.push(error);
                None
            }
        }
    }

    fn into_result(self) -> Result<(), SpecError> {
        match self.0.len() {
            0 => Ok(()),
            1 => Err(self
                .0
                .into_iter()
                .next()
                .expect("checked length is exactly 1")),
            _ => {
                let details: Vec<String> = self
                    .0
                    .into_iter()
                    .map(|error| match error {
                        SpecError::Invalid(detail) => detail,
                        other => other.to_string(),
                    })
                    .collect();
                Err(SpecError::Invalid(details.join("; ")))
            }
        }
    }
}

/// Which section of a spec owns a condition key.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Owner {
    Runner,
    Conditions,
    Grid,
    Copies,
    CellParam,
    ConditionsFrom,
    Digests,
}

/// Single condition-ownership table ensuring no two sections claim the same condition key.
struct ConditionOwners {
    owners: BTreeMap<String, Owner>,
}

impl ConditionOwners {
    fn new() -> Self {
        let mut owners = BTreeMap::new();
        for reserved in RESERVED_CONDITIONS {
            owners.insert((*reserved).to_string(), Owner::Runner);
        }
        Self { owners }
    }

    /// Claims `key` for `owner`. Clashes with runner-reserved names report `Invalid`; clashes
    /// between spec sections report `NameClash` (or a specific guidance message for `copies`).
    fn claim(&mut self, key: &str, owner: Owner, errors: &mut Errors) {
        if let Some(existing) = self.owners.get(key).copied() {
            match (existing, owner) {
                (Owner::Runner, _) => errors.invalid(format!(
                    "'{key}' is a condition the runner sets; use another name"
                )),
                (Owner::Conditions, Owner::Copies) | (Owner::Copies, Owner::Conditions) => errors
                    .invalid(
                        "copies is recorded as a condition of every run; leave it out of conditions",
                    ),
                (Owner::Grid, Owner::CellParam) | (Owner::CellParam, Owner::Grid) => errors
                    .invalid(
                        "a grid parameter named cell and [[cell]] entries; the cells are the parameter cell",
                    ),
                _ => errors.push(SpecError::NameClash(key.to_string())),
            }
        } else {
            self.owners.insert(key.to_string(), owner);
        }
    }

    /// Checks a `[[cell]].conditions` key against all shared condition owners without preventing
    /// distinct `[[cell]]` entries from setting the same cell-local condition key.
    fn check_cell_condition(&self, key: &str, errors: &mut Errors) {
        if let Some(existing) = self.owners.get(key).copied() {
            if existing != Owner::Conditions {
                errors.push(SpecError::NameClash(key.to_string()));
            }
        }
    }
}

/// Parses and validates a spec from TOML text, collecting all semantic errors across sections.
pub(crate) fn parse_spec(text: &str) -> Result<Spec, SpecError> {
    let raw: Raw = toml::from_str(text).map_err(|e| SpecError::Invalid(e.to_string()))?;
    let mut errors = Errors::default();

    if raw.spec != VERSION {
        errors.invalid(format!(
            "spec = {} is not supported; use spec = {VERSION}",
            raw.spec
        ));
    }
    if let Err(e) = check_name(&raw.measurement) {
        errors.invalid(format!("measurement: {e}"));
    }
    if raw.repeat < 1 {
        errors.invalid("repeat must be at least 1");
    }
    let timeout = errors
        .collect(parse_timeout(&raw.timeout))
        .unwrap_or_default();

    let every_cell_has_a_command =
        !raw.cell.is_empty() && raw.cell.iter().all(|cell| cell.command.is_some());
    let command = match &raw.command {
        None if raw.service.is_none() && !every_cell_has_a_command => {
            errors.invalid(
                "command is required in a spec without a [service], unless every [[cell]] has one",
            );
            None
        }
        None => None,
        Some(command) if command.is_empty() => {
            errors.invalid("command must name a program");
            None
        }
        Some(command) => templates_in("command", command, &mut errors.0),
    };

    let mut owners = ConditionOwners::new();

    for key in raw.conditions.keys() {
        if let Err(e) = check_name(key) {
            errors.invalid(format!("condition: {e}"));
        } else {
            owners.claim(key, Owner::Conditions, &mut errors);
        }
    }

    let mut grid = Vec::new();
    for (name, values) in &raw.grid {
        if let Err(e) = check_name(name) {
            errors.invalid(format!("grid parameter: {e}"));
            continue;
        }
        if values.is_empty() {
            errors.invalid(format!("grid parameter '{name}' has no values"));
        }
        owners.claim(name, Owner::Grid, &mut errors);
        let parsed_values: Vec<Value> = values
            .iter()
            .filter_map(|value| errors.collect(grid_value(name, value)))
            .collect();
        if name == COPIES {
            for value in &parsed_values {
                errors.collect(copies_value(value));
            }
        }
        grid.push((name.clone(), parsed_values));
    }

    let copies = match (raw.copies, raw.grid.contains_key(COPIES)) {
        (Some(_), true) => {
            errors.invalid("copies is set both as a number and as a grid parameter; set one");
            None
        }
        (Some(number), false) => {
            owners.claim(COPIES, Owner::Copies, &mut errors);
            errors
                .collect(copies_value(&Value::Int(number)))
                .map(Copies::Fixed)
        }
        (None, true) => Some(Copies::Grid),
        (None, false) => None,
    };

    if copies.is_some() {
        for (present, what) in [
            (raw.service.is_some(), "a [service]"),
            (raw.http.is_some(), "an http request"),
            (!raw.prediction.is_empty(), "a [[prediction]]"),
        ] {
            if present {
                errors.invalid(format!(
                    "a spec with copies has no {what}; each would need its own rule for several copies"
                ));
            }
        }
    }

    if raw.output == Output::Lines {
        // A service of lifetime cell serves every run of a cell, so its lines are the cell's
        // runs; a service of lifetime run gives its start to one execution, so it is refused.
        let run_service = raw
            .service
            .as_ref()
            .is_some_and(|service| service.lifetime == Lifetime::Run);
        for (present, what) in [
            (copies.is_some(), "copies"),
            (run_service, "a [service] of lifetime run"),
            (raw.http.is_some(), "an http request"),
            (!raw.prediction.is_empty(), "a [[prediction]]"),
        ] {
            if present {
                errors.invalid(format!(
                    "output = \"lines\" and {what}: {what} gives meaning to one execution, one run; use output = \"one\""
                ));
            }
        }
    }

    let http = raw.http.and_then(|field| http_spec(field, &mut errors));
    let predictions = validate_predictions(raw.prediction, &mut errors);
    let observe = observe_entries(raw.observe, &predictions, &mut errors.0);

    if raw.output == Output::None && !observe.is_empty() {
        errors.invalid(
            "output = \"none\" and [[observe]]: the entries would read an output that is not read; use output = \"one\"",
        );
    }
    if !observe.is_empty() && command.is_none() && !every_cell_has_a_command {
        errors.invalid("[[observe]] reads the command's output, and the spec has no command");
    }

    let service = raw.service.and_then(|service| {
        if service.command.is_empty() {
            errors.invalid("service.command must name a program");
        }
        errors.collect(check_url("service.ready", &service.ready));
        let cmd = templates_in("service.command", &service.command, &mut errors.0);
        let ready_timeout = errors.collect(parse_timeout(&service.ready_timeout));
        Some(ServiceSpec {
            command: cmd?,
            ready: service.ready,
            ready_timeout: ready_timeout?,
            lifetime: service.lifetime,
        })
    });

    let group = raw
        .group
        .as_deref()
        .and_then(|g| errors.collect(template_in("group", g)));

    let setup = parse_step("setup", &raw.setup, &mut errors);
    if setup.iter().flatten().any(|t| t.params().next().is_some()) {
        errors.invalid("setup runs once for the spec, so it has no placeholders");
    }
    let prepare = parse_step("prepare", &raw.prepare, &mut errors);
    let cleanup = parse_step("cleanup", &raw.cleanup, &mut errors);
    let env = env_entries_in("env", &raw.env, &mut errors.0);

    if !raw.cell.is_empty() {
        owners.claim(CELL, Owner::CellParam, &mut errors);
    }

    let empty_cell = Cell { params: Vec::new() };
    let mut conditions_from = Vec::new();
    for (name, argv) in &raw.conditions_from {
        if let Err(e) = check_name(name) {
            errors.invalid(format!("conditions_from: {e}"));
            continue;
        }
        if argv.is_empty() {
            errors.invalid(format!("conditions_from.{name} must name a program"));
        }
        owners.claim(name, Owner::ConditionsFrom, &mut errors);
        if let Some(parsed) = templates_in(&format!("conditions_from.{name}"), argv, &mut errors.0)
        {
            if parsed.iter().any(|t| t.params().next().is_some()) {
                errors.invalid(format!(
                    "conditions_from.{name} runs once for the spec, so it has no placeholders"
                ));
            } else if let Some(unescaped) = errors.collect(
                parsed
                    .iter()
                    .map(|t| t.fill(&empty_cell))
                    .collect::<Result<Vec<_>, _>>(),
            ) {
                conditions_from.push((name.clone(), unescaped));
            }
        }
    }

    let mut digests = Vec::new();
    for (name, path) in &raw.digests {
        let key = format!("{name}{DIGEST_SUFFIX}");
        if let Err(e) = check_name(&key) {
            errors.invalid(format!("digests: {e}"));
            continue;
        }
        if path.is_empty() {
            errors.invalid(format!("digests.{name} names no file"));
        }
        owners.claim(&key, Owner::Digests, &mut errors);
        digests.push((name.clone(), path.clone()));
    }

    let mut cell_specs: Vec<CellSpec> = Vec::new();
    for (index, cell) in raw.cell.iter().enumerate() {
        let cell_path = format!("cell[{index}] ('{}')", cell.name);
        if let Err(e) = check_name(&cell.name) {
            errors.invalid(format!("cell[{index}].name: {e}"));
        } else if cell_specs.iter().any(|c| c.name == cell.name) {
            errors.invalid(format!(
                "cell[{index}].name: two cells are named '{}'",
                cell.name
            ));
        }
        for key in cell.conditions.keys() {
            if let Err(e) = check_name(key) {
                errors.invalid(format!("{cell_path}.conditions.{key}: {e}"));
            } else {
                owners.check_cell_condition(key, &mut errors);
            }
        }
        let cell_command = parse_step(&format!("{cell_path}.command"), &cell.command, &mut errors);
        let cell_env = env_entries_in(&format!("{cell_path}.env"), &cell.env, &mut errors.0);
        let cell_prepare = parse_step(&format!("{cell_path}.prepare"), &cell.prepare, &mut errors);
        cell_specs.push(CellSpec {
            name: cell.name.clone(),
            command: cell_command,
            env: cell_env,
            prepare: cell_prepare,
            conditions: cell.conditions.clone(),
        });
    }

    if !cell_specs.is_empty() {
        grid.push((
            CELL.to_string(),
            cell_specs
                .iter()
                .map(|c| Value::Text(c.name.clone()))
                .collect(),
        ));
        grid.sort_by(|a, b| a.0.cmp(&b.0));
    }

    let order = match (raw.order, raw.seed) {
        (None | Some(RawOrder::Cells), None) => SpecOrder::Cells,
        (Some(RawOrder::Interleaved), None) => SpecOrder::Interleaved,
        (Some(RawOrder::Shuffled), seed) => SpecOrder::Shuffled { seed },
        (_, Some(_)) => {
            errors.invalid("seed is only for order = \"shuffled\"");
            SpecOrder::Cells
        }
    };
    if order != SpecOrder::Cells
        && service
            .as_ref()
            .is_some_and(|s| s.lifetime == Lifetime::Cell)
    {
        errors.invalid(
            "a service with lifetime = \"cell\" lives for a cell's runs, which need order = \"cells\"; use lifetime = \"run\"",
        );
    }

    if let Some(fixed) = group.as_ref().and_then(Template::fixed) {
        if let Err(e) = check_name(&fixed) {
            errors.invalid(format!("group: {e}"));
        }
    }

    let spec = Spec {
        measurement: raw.measurement,
        command,
        timeout,
        repeat: raw.repeat,
        warmup: raw.warmup,
        group,
        http,
        service,
        predictions,
        copies,
        output: raw.output,
        observe,
        conditions: raw.conditions,
        grid,
        setup,
        prepare,
        cleanup,
        env,
        cell_specs,
        order,
        conditions_from,
        digests,
    };
    check_placeholders(&spec, &mut errors);
    errors.into_result()?;
    Ok(spec)
}

fn parse_step(
    field: &str,
    argv: &Option<Vec<String>>,
    errors: &mut Errors,
) -> Option<Vec<Template>> {
    match argv {
        None => None,
        Some(argv) if argv.is_empty() => {
            errors.invalid(format!("{field} must name a program"));
            None
        }
        Some(argv) => templates_in(field, argv, &mut errors.0),
    }
}

fn check_placeholders(spec: &Spec, errors: &mut Errors) {
    let mut known: Vec<String> = spec.grid.iter().map(|(name, _)| name.clone()).collect();
    known.sort();
    let mut check = |field: String, template: &Template| {
        for name in template.params() {
            if !known.iter().any(|k| k == name) {
                errors.push(SpecError::Placeholder {
                    name: name.to_string(),
                    field: Some(field.clone()),
                    known: known.clone(),
                });
            }
        }
    };
    if let Some(cmd) = &spec.command {
        for (i, t) in cmd.iter().enumerate() {
            check(format!("command[{i}]"), t);
        }
    }
    if let Some(prepare) = &spec.prepare {
        for (i, t) in prepare.iter().enumerate() {
            check(format!("prepare[{i}]"), t);
        }
    }
    if let Some(cleanup) = &spec.cleanup {
        for (i, t) in cleanup.iter().enumerate() {
            check(format!("cleanup[{i}]"), t);
        }
    }
    for (k, t) in &spec.env {
        check(format!("env.{k}"), t);
    }
    for (ci, cell) in spec.cell_specs.iter().enumerate() {
        let prefix = format!("cell[{ci}] ('{}')", cell.name);
        if let Some(cmd) = &cell.command {
            for (i, t) in cmd.iter().enumerate() {
                check(format!("{prefix}.command[{i}]"), t);
            }
        }
        if let Some(prepare) = &cell.prepare {
            for (i, t) in prepare.iter().enumerate() {
                check(format!("{prefix}.prepare[{i}]"), t);
            }
        }
        for (k, t) in &cell.env {
            check(format!("{prefix}.env.{k}"), t);
        }
    }
    if let Some(service) = &spec.service {
        for (i, t) in service.command.iter().enumerate() {
            check(format!("service.command[{i}]"), t);
        }
    }
    for (pi, prediction) in spec.predictions.iter().enumerate() {
        for (i, t) in prediction.command.iter().enumerate() {
            check(
                format!("prediction[{pi}] ('{}').command[{i}]", prediction.name),
                t,
            );
        }
    }
    if let Some(http) = &spec.http {
        if let Some(body) = &http.body {
            match body {
                BodyTemplate::Text(t) => check("http.body".to_string(), t),
                BodyTemplate::File(t) => check("http.body_file".to_string(), t),
            }
        }
    }
    if let Some(group) = &spec.group {
        check("group".to_string(), group);
    }
}

/// The `http` table. The string form is refused, and the table form named (ADR 23x5).
fn http_spec(field: RawHttpField, errors: &mut Errors) -> Option<HttpSpec> {
    let raw = match field {
        RawHttpField::LegacyString(url) => {
            errors.invalid(format!(
                "http = \"{url}\" is no longer read; write http = {{ url = \"{url}\" }}, with method, body and content_type if needed"
            ));
            return None;
        }
        RawHttpField::Table(raw) => raw,
    };
    let mut ok = true;
    if let Err(error) = check_url("http.url", &raw.url) {
        errors.push(error);
        ok = false;
    }
    let has_body_input = raw.body.is_some() || raw.body_file.is_some();
    let body = match (raw.body.as_deref(), raw.body_file.as_deref()) {
        (Some(_), Some(_)) => {
            errors.invalid("http.body and http.body_file are two ways to give the body; set one");
            ok = false;
            None
        }
        (Some(text), None) => match template_in("http.body", text) {
            Ok(parsed) => Some(BodyTemplate::Text(parsed)),
            Err(error) => {
                errors.push(error);
                ok = false;
                None
            }
        },
        (None, Some("")) => {
            errors.invalid("http.body_file must name a file");
            ok = false;
            None
        }
        (None, Some(path)) => match template_in("http.body_file", path) {
            Ok(parsed) => Some(BodyTemplate::File(parsed)),
            Err(error) => {
                errors.push(error);
                ok = false;
                None
            }
        },
        (None, None) => None,
    };
    if has_body_input && raw.method != Method::Post {
        errors.invalid("http.body and http.body_file are only sent with method = \"POST\"");
        ok = false;
    }
    if raw.content_type.is_some() && !has_body_input {
        errors.invalid(
            "http.content_type is the type of a body; set body or body_file, or leave it out",
        );
        ok = false;
    }
    let content_type = raw
        .content_type
        .unwrap_or_else(|| DEFAULT_CONTENT_TYPE.to_string());
    if !is_header_value(&content_type) {
        errors.invalid(format!(
            "http.content_type '{content_type}' must be printable ASCII, not blank, with no space at either end"
        ));
        ok = false;
    }
    ok.then_some(HttpSpec {
        url: raw.url,
        method: raw.method,
        body,
        content_type,
    })
}

/// The `[[prediction]]` tables, each checked, and checked against each other.
fn validate_predictions(raw: Vec<RawPrediction>, errors: &mut Errors) -> Vec<PredictionSpec> {
    let mut checked: Vec<PredictionSpec> = Vec::new();
    for (index, prediction) in raw.into_iter().enumerate() {
        let name = &prediction.name;
        let path = format!("prediction[{index}] ('{name}')");
        let mut ok = true;
        if let Err(e) = check_name(name) {
            errors.invalid(format!("prediction[{index}].name: {e}"));
            ok = false;
        } else if check_name(&format!("{PREDICTION_CONDITION}{name}")).is_err() {
            errors.invalid(format!(
                "prediction[{index}].name: prediction name '{name}' is too long: {PREDICTION_CONDITION}{name} must be a condition name"
            ));
            ok = false;
        }
        if let Err(e) = check_name(&prediction.of) {
            errors.invalid(format!("{path}.of: {e}"));
            ok = false;
        }
        if prediction.command.is_empty() {
            errors.invalid(format!("{path}.command must name a program"));
            ok = false;
        }
        if !is_pointer(&prediction.value) {
            errors.invalid(format!(
                "{path}.value: '{}' must be a JSON Pointer, such as \"/memory/total\"",
                prediction.value
            ));
            ok = false;
        }
        if prediction.unit.trim().is_empty() {
            errors.invalid(format!("{path}.unit must not be blank"));
            ok = false;
        }
        if checked.iter().any(|other| other.name == *name) {
            errors.invalid(format!(
                "prediction[{index}].name: prediction name '{name}' is used twice"
            ));
            ok = false;
        }
        let command = templates_in(
            &format!("{path}.command"),
            &prediction.command,
            &mut errors.0,
        );
        if ok {
            if let Some(command) = command {
                checked.push(PredictionSpec {
                    name: prediction.name,
                    of: prediction.of,
                    command,
                    value: prediction.value,
                    unit: prediction.unit,
                });
            }
        }
    }
    for (index, prediction) in checked.iter().enumerate() {
        if checked.iter().any(|other| other.name == prediction.of) {
            errors.invalid(format!(
                "prediction[{index}] ('{}').of: names '{}', which is a prediction and not a measured number",
                prediction.name, prediction.of
            ));
        }
    }
    checked
}

fn grid_value(name: &str, value: &toml::Value) -> Result<Value, SpecError> {
    match value {
        toml::Value::String(text) => Ok(Value::Text(text.clone())),
        toml::Value::Integer(number) => Ok(Value::Int(*number)),
        toml::Value::Float(number) if number.is_finite() => Ok(Value::Float(*number)),
        toml::Value::Boolean(flag) => Ok(Value::Bool(*flag)),
        _ => Err(SpecError::Invalid(format!(
            "grid parameter '{name}': values must be strings, integers, floats or booleans"
        ))),
    }
}
