//! Measurement specs of ledgerbook (ADR 0006): a TOML file that names a command, a grid of
//! parameters, the runs per cell and the time limit. This crate parses and checks a spec and expands
//! its grid. It starts nothing and stores nothing.

// Every public item is documented: a product that depends on ledgerbook reads this API in rustdoc.
#![warn(missing_docs)]

use std::collections::BTreeMap;
use std::fmt;
use std::time::Duration;

use ledgerbook::domain::{check_name, Conditions};
use serde::Deserialize;
use serde_json::{json, Value as Json};
use sha2::{Digest, Sha256};

/// The spec format version this crate reads. A spec names it in `spec = 1`.
pub const VERSION: u32 = 1;

/// The most cells a grid may have. A larger grid is refused, so a typo cannot start days of work.
pub const MAX_CELLS: usize = 1000;

/// A grid value. Its text form is what placeholders and conditions show.
#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    /// A word.
    Text(String),
    /// An integer.
    Int(i64),
    /// A float.
    Float(f64),
    /// A boolean.
    Bool(bool),
}

impl Value {
    /// The value as text, as a placeholder or a condition shows it.
    pub fn render(&self) -> String {
        match self {
            Self::Text(text) => text.clone(),
            Self::Int(number) => number.to_string(),
            Self::Float(number) => number.to_string(),
            Self::Bool(flag) => flag.to_string(),
        }
    }
}

/// A piece of a template: fixed text, or a placeholder for a grid parameter.
#[derive(Debug, Clone, PartialEq)]
enum Part {
    Text(String),
    Param(String),
}

/// A string with `{name}` placeholders, such as a command argument or a group.
#[derive(Debug, Clone, PartialEq)]
pub struct Template(Vec<Part>);

impl Template {
    /// The placeholders the template names, in order.
    fn params(&self) -> impl Iterator<Item = &str> {
        self.0.iter().filter_map(|part| match part {
            Part::Param(name) => Some(name.as_str()),
            Part::Text(_) => None,
        })
    }

    /// The text of a template with no placeholders.
    fn fixed(&self) -> Option<String> {
        self.0
            .iter()
            .try_fold(String::new(), |mut text, part| match part {
                Part::Text(fixed) => {
                    text.push_str(fixed);
                    Some(text)
                }
                Part::Param(_) => None,
            })
    }

    fn fill(&self, cell: &Cell) -> Result<String, SpecError> {
        let mut text = String::new();
        for part in &self.0 {
            match part {
                Part::Text(fixed) => text.push_str(fixed),
                Part::Param(name) => text.push_str(&cell.value(name)?.render()),
            }
        }
        Ok(text)
    }
}

/// One combination of grid values. Parameters are in name order.
#[derive(Debug, Clone, PartialEq)]
pub struct Cell {
    /// The values of the cell, one for each parameter, in name order.
    pub params: Vec<(String, Value)>,
}

impl Cell {
    fn value(&self, name: &str) -> Result<&Value, SpecError> {
        self.params
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value)
            .ok_or_else(|| SpecError::Placeholder(name.to_string()))
    }
}

/// How long a spec's service lives (ADR 0008).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Lifetime {
    /// One service for a cell's warm-up and recorded runs.
    #[default]
    Cell,
    /// A service started and stopped around every run.
    Run,
}

/// A service the runner starts before the measured command and stops after it (ADR 0008).
#[derive(Debug, Clone, PartialEq)]
pub struct ServiceSpec {
    command: Vec<Template>,
    /// A URL polled with GET until it answers 2xx.
    pub ready: String,
    /// How long the service may take to be ready.
    pub ready_timeout: Duration,
    /// How long one service lives.
    pub lifetime: Lifetime,
}

/// A parsed, checked spec.
#[derive(Debug, Clone, PartialEq)]
pub struct Spec {
    /// What is measured: a name.
    pub measurement: String,
    command: Vec<Template>,
    /// The time limit of each run.
    pub timeout: Duration,
    /// The number of recorded runs of each cell.
    pub repeat: u32,
    /// The number of runs of each cell that are not recorded.
    pub warmup: u32,
    group: Option<Template>,
    /// A URL the runner requests after each passing command (ADR 0007).
    pub http: Option<String>,
    /// The service to run while the command is measured, if any.
    pub service: Option<ServiceSpec>,
    /// Facts that hold for every run of the spec.
    pub conditions: Conditions,
    /// The parameters, in name order, each with its values in the order given.
    pub grid: Vec<(String, Vec<Value>)>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
/// Why a spec was refused.
pub enum SpecError {
    /// The spec is not valid. The detail names the field or the line.
    Invalid(String),
    /// A placeholder names no grid parameter.
    Placeholder(String),
    /// The grid has more cells than [`MAX_CELLS`].
    TooLarge(usize),
    /// A grid parameter and a condition have the same name.
    NameClash(String),
}

impl fmt::Display for SpecError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Invalid(detail) => write!(f, "the spec is not valid: {detail}"),
            Self::Placeholder(name) => {
                write!(f, "'{{{name}}}' names no grid parameter of the spec")
            }
            Self::TooLarge(cells) => {
                write!(f, "the grid has {cells} cells; the limit is {MAX_CELLS}")
            }
            Self::NameClash(name) => {
                write!(f, "'{name}' is both a grid parameter and a condition")
            }
        }
    }
}

impl std::error::Error for SpecError {}

/// The file as written. Unknown fields are refused by the parser.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Raw {
    spec: u32,
    measurement: String,
    command: Vec<String>,
    timeout: String,
    repeat: u32,
    #[serde(default)]
    warmup: u32,
    group: Option<String>,
    http: Option<String>,
    service: Option<RawService>,
    #[serde(default)]
    conditions: BTreeMap<String, String>,
    #[serde(default)]
    grid: BTreeMap<String, Vec<toml::Value>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawService {
    command: Vec<String>,
    ready: String,
    ready_timeout: String,
    #[serde(default)]
    lifetime: Lifetime,
}

impl Spec {
    /// Parses and checks a spec from its text.
    pub fn parse(text: &str) -> Result<Spec, SpecError> {
        let raw: Raw = toml::from_str(text).map_err(|e| SpecError::Invalid(e.to_string()))?;
        if raw.spec != VERSION {
            return Err(invalid(format!(
                "spec = {} is not supported; use spec = {VERSION}",
                raw.spec
            )));
        }
        check_name(&raw.measurement).map_err(|e| invalid(format!("measurement: {e}")))?;
        if raw.repeat < 1 {
            return Err(invalid("repeat must be at least 1".to_string()));
        }
        let timeout = parse_timeout(&raw.timeout)?;
        if raw.command.is_empty() {
            return Err(invalid("command must name a program".to_string()));
        }
        let command = raw
            .command
            .iter()
            .map(|argument| template(argument))
            .collect::<Result<Vec<_>, _>>()?;

        let mut grid = Vec::new();
        for (name, values) in &raw.grid {
            check_name(name).map_err(|e| invalid(format!("grid parameter: {e}")))?;
            if values.is_empty() {
                return Err(invalid(format!("grid parameter '{name}' has no values")));
            }
            if raw.conditions.contains_key(name) {
                return Err(SpecError::NameClash(name.clone()));
            }
            let values = values
                .iter()
                .map(|value| grid_value(name, value))
                .collect::<Result<Vec<_>, _>>()?;
            grid.push((name.clone(), values));
        }
        for key in raw.conditions.keys() {
            check_name(key).map_err(|e| invalid(format!("condition: {e}")))?;
        }

        if let Some(url) = &raw.http {
            check_url("http", url)?;
        }
        let service = raw
            .service
            .map(|service| -> Result<ServiceSpec, SpecError> {
                if service.command.is_empty() {
                    return Err(invalid("service command must name a program".to_string()));
                }
                check_url("service ready", &service.ready)?;
                Ok(ServiceSpec {
                    command: service
                        .command
                        .iter()
                        .map(|argument| template(argument))
                        .collect::<Result<Vec<_>, _>>()?,
                    ready: service.ready,
                    ready_timeout: parse_timeout(&service.ready_timeout)?,
                    lifetime: service.lifetime,
                })
            })
            .transpose()?;
        let group = raw.group.as_deref().map(template).transpose()?;
        if let Some(fixed) = group.as_ref().and_then(Template::fixed) {
            check_name(&fixed).map_err(|e| invalid(format!("group: {e}")))?;
        }
        let spec = Spec {
            measurement: raw.measurement,
            command,
            timeout,
            repeat: raw.repeat,
            warmup: raw.warmup,
            group,
            http: raw.http,
            service,
            conditions: raw.conditions.into_iter().collect(),
            grid,
        };
        spec.check_placeholders()?;
        Ok(spec)
    }

    fn check_placeholders(&self) -> Result<(), SpecError> {
        let names: Vec<&str> = self.grid.iter().map(|(name, _)| name.as_str()).collect();
        let service_command = self
            .service
            .iter()
            .flat_map(|service| service.command.iter());
        let used = self
            .command
            .iter()
            .chain(service_command)
            .chain(self.group.iter())
            .flat_map(|template| template.params());
        for name in used {
            if !names.contains(&name) {
                return Err(SpecError::Placeholder(name.to_string()));
            }
        }
        Ok(())
    }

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
                check_name(&group)
                    .map_err(|e| invalid(format!("group: {e}; set `group` in the spec")))?;
            }
        }
        Ok(cells)
    }

    /// The command for one cell, with its placeholders filled in.
    pub fn command_for(&self, cell: &Cell) -> Result<Vec<String>, SpecError> {
        self.command
            .iter()
            .map(|argument| argument.fill(cell))
            .collect()
    }

    /// The service command for one cell, with its placeholders filled in, when the spec has a service.
    pub fn service_command_for(&self, cell: &Cell) -> Result<Option<Vec<String>>, SpecError> {
        self.service
            .as_ref()
            .map(|service| service.command.iter().map(|a| a.fill(cell)).collect())
            .transpose()
    }

    /// The group of the runs of one cell: `group` with its placeholders filled in, or `None` when
    /// the spec sets no group and the cell has no grid parameters.
    pub fn group_for(&self, cell: &Cell) -> Result<Option<String>, SpecError> {
        match &self.group {
            Some(group) => Ok(Some(group.fill(cell)?)),
            None if cell.params.is_empty() => Ok(None),
            None => Ok(Some(default_group(cell))),
        }
    }

    /// The conditions of the runs of one cell: the spec's own, and the cell's grid values.
    pub fn conditions_for(&self, cell: &Cell) -> Conditions {
        let mut conditions = self.conditions.clone();
        for (name, value) in &cell.params {
            conditions.insert(name.clone(), value.render());
        }
        conditions
    }

    /// The JSON form of the spec's grid cells, for `spec check`.
    pub fn describe(&self, cell: &Cell) -> Result<Json, SpecError> {
        Ok(json!({
            "params": cell.params.iter().map(|(k, v)| (k.clone(), json!(v.render()))).collect::<serde_json::Map<String, Json>>(),
            "group": self.group_for(cell)?,
            "command": self.command_for(cell)?,
            "service": self.service_command_for(cell)?,
        }))
    }
}

/// The SHA-256 of a spec's bytes, in lower-case hex. It identifies the spec a run came from.
pub fn sha256_hex(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

fn invalid(detail: String) -> SpecError {
    SpecError::Invalid(detail)
}

/// A URL the runner requests: `http://` or `https://`, a host after it, and no white space.
fn check_url(field: &str, url: &str) -> Result<(), SpecError> {
    let rest = url
        .strip_prefix("http://")
        .or_else(|| url.strip_prefix("https://"));
    match rest {
        Some(rest) if !rest.is_empty() && !url.chars().any(char::is_whitespace) => Ok(()),
        _ => Err(invalid(format!(
            "{field} '{url}' must be an http:// or https:// URL without spaces"
        ))),
    }
}

/// Parses `{name}` placeholders and `{{`, `}}` escapes.
fn template(text: &str) -> Result<Template, SpecError> {
    let mut parts = Vec::new();
    let mut fixed = String::new();
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '{' if chars.peek() == Some(&'{') => {
                chars.next();
                fixed.push('{');
            }
            '}' if chars.peek() == Some(&'}') => {
                chars.next();
                fixed.push('}');
            }
            '{' => {
                let mut name = String::new();
                loop {
                    match chars.next() {
                        Some('}') => break,
                        Some(next) => name.push(next),
                        None => {
                            return Err(invalid(format!("'{text}' has a '{{' without its '}}'")))
                        }
                    }
                }
                check_name(&name)
                    .map_err(|_| invalid(format!("'{{{name}}}' is not a placeholder name")))?;
                if !fixed.is_empty() {
                    parts.push(Part::Text(std::mem::take(&mut fixed)));
                }
                parts.push(Part::Param(name));
            }
            '}' => return Err(invalid(format!("'{text}' has a '}}' without its '{{'"))),
            other => fixed.push(other),
        }
    }
    if !fixed.is_empty() {
        parts.push(Part::Text(fixed));
    }
    Ok(Template(parts))
}

fn grid_value(name: &str, value: &toml::Value) -> Result<Value, SpecError> {
    match value {
        toml::Value::String(text) => Ok(Value::Text(text.clone())),
        toml::Value::Integer(number) => Ok(Value::Int(*number)),
        toml::Value::Float(number) if number.is_finite() => Ok(Value::Float(*number)),
        toml::Value::Boolean(flag) => Ok(Value::Bool(*flag)),
        _ => Err(invalid(format!(
            "grid parameter '{name}': values must be strings, integers, floats or booleans"
        ))),
    }
}

/// Parses a time limit such as `500ms`, `30s`, `10m` or `2h`. It must be more than zero.
pub fn parse_timeout(text: &str) -> Result<Duration, SpecError> {
    let bad = || {
        invalid(format!(
            "timeout '{text}' must be a number and ms, s, m or h, such as \"10m\""
        ))
    };
    let split = text.find(|c: char| !c.is_ascii_digit()).ok_or_else(bad)?;
    let (digits, unit) = text.split_at(split);
    let number: u64 = digits.parse().map_err(|_| bad())?;
    let duration = match unit {
        "ms" => Duration::from_millis(number),
        "s" => Duration::from_secs(number),
        "m" => Duration::from_secs(number.checked_mul(60).ok_or_else(bad)?),
        "h" => Duration::from_secs(number.checked_mul(3600).ok_or_else(bad)?),
        _ => return Err(bad()),
    };
    if duration.is_zero() {
        return Err(invalid(format!("timeout '{text}' must be more than zero")));
    }
    Ok(duration)
}

/// The group of a cell that the spec does not name: its grid values joined by `_`.
fn default_group(cell: &Cell) -> String {
    cell.params
        .iter()
        .map(|(_, value)| value.render())
        .collect::<Vec<_>>()
        .join("_")
}

/// The JSON Schema of a spec, as its TOML text reads when it is taken as JSON. The tests check that
/// it accepts and refuses the same specs as [`Spec::parse`].
pub fn schema() -> Json {
    let scalar = json!({ "type": ["string", "integer", "number", "boolean"] });
    json!({
        "$schema": "https://json-schema.org/draft/2020-12/schema",
        "title": "ledgerbook measurement spec",
        "description": "A TOML file. `ledgerbook spec run FILE` runs it over its grid; each run is recorded.",
        "type": "object",
        "required": ["spec", "measurement", "command", "timeout", "repeat"],
        "additionalProperties": false,
        "properties": {
            "spec": { "const": VERSION, "description": "The format version." },
            "measurement": { "type": "string", "pattern": "^[A-Za-z0-9_.-]{1,128}$" },
            "command": {
                "type": "array", "minItems": 1, "items": { "type": "string" },
                "description": "The program and its arguments; no shell. `{name}` is replaced by the cell's value of grid parameter `name`.",
            },
            "timeout": {
                "type": "string", "pattern": "^[0-9]*[1-9][0-9]*(ms|s|m|h)$",
                "description": "The time limit of each run, such as \"10m\". Must be more than zero.",
            },
            "repeat": { "type": "integer", "minimum": 1, "description": "Recorded runs per cell." },
            "warmup": { "type": "integer", "minimum": 0, "description": "Runs per cell that are not recorded." },
            "service": {
                "type": "object",
                "required": ["command", "ready", "ready_timeout"],
                "additionalProperties": false,
                "description": "A service the runner starts before the command and stops after it (ADR 0008). It must stay in the foreground.",
                "properties": {
                    "command": { "type": "array", "minItems": 1, "items": { "type": "string" },
                        "description": "The program and its arguments; no shell. Placeholders as in the spec's command." },
                    "ready": { "type": "string", "pattern": "^https?://\\S+$",
                        "description": "A URL polled with GET until it answers 2xx." },
                    "ready_timeout": { "type": "string", "pattern": "^[0-9]*[1-9][0-9]*(ms|s|m|h)$",
                        "description": "How long the service may take to be ready, such as \"5m\"." },
                    "lifetime": { "enum": ["cell", "run"],
                        "description": "cell (default): one service per cell. run: a service per run, with the observation service_ready." },
                },
            },
            "http": { "type": "string", "pattern": "^https?://\\S+$", "description": "A URL the runner requests with a GET after each command that passes; its timings are recorded (ADR 0007)." },
            "group": { "type": "string", "pattern": "^([A-Za-z0-9_.-]|\\{[A-Za-z0-9_.-]+\\})+$", "description": "The group of the runs; placeholders allowed. Default: the grid values joined by `_`." },
            "conditions": {
                "type": "object", "additionalProperties": { "type": "string" },
                "propertyNames": { "pattern": "^[A-Za-z0-9_.-]{1,128}$" },
                "description": "Facts that hold for every run.",
            },
            "grid": {
                "type": "object",
                "propertyNames": { "pattern": "^[A-Za-z0-9_.-]{1,128}$" },
                "additionalProperties": { "type": "array", "minItems": 1, "items": scalar },
                "description": "The parameters. The runner runs every combination; at most 1000 cells.",
            },
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use ledgerbook_testkit::mutate::each_change;

    const SPEC: &str = r#"
spec = 1
measurement = "cold-load"
command = ["./bench.sh", "--model", "{model}", "--context", "{context}"]
timeout = "10m"
repeat = 5
warmup = 1
conditions = { cache = "cold" }

[grid]
model = ["devstral-q3ks", "qwen-q4"]
context = [4096, 8192]
"#;

    #[test]
    fn a_spec_reads_its_fields() {
        let spec = Spec::parse(SPEC).expect("a valid spec");
        assert_eq!(spec.measurement, "cold-load");
        assert_eq!(spec.timeout, Duration::from_secs(600));
        assert_eq!((spec.repeat, spec.warmup), (5, 1));
        assert_eq!(
            spec.conditions.get("cache").map(String::as_str),
            Some("cold")
        );
    }

    #[test]
    fn the_grid_is_every_combination_in_grid_order() {
        let cells = Spec::parse(SPEC).unwrap().cells().unwrap();
        let described: Vec<String> = cells
            .iter()
            .map(|cell| {
                cell.params
                    .iter()
                    .map(|(k, v)| format!("{k}={}", v.render()))
                    .collect::<Vec<_>>()
                    .join(" ")
            })
            .collect();
        assert_eq!(
            described,
            [
                "context=4096 model=devstral-q3ks",
                "context=4096 model=qwen-q4",
                "context=8192 model=devstral-q3ks",
                "context=8192 model=qwen-q4",
            ]
        );
    }

    #[test]
    fn placeholders_are_filled_per_cell() {
        let spec = Spec::parse(SPEC).unwrap();
        let cell = &spec.cells().unwrap()[2];
        assert_eq!(
            spec.command_for(cell).unwrap(),
            [
                "./bench.sh",
                "--model",
                "devstral-q3ks",
                "--context",
                "8192"
            ]
        );
    }

    #[test]
    fn grid_values_become_conditions_next_to_the_spec_conditions() {
        let spec = Spec::parse(SPEC).unwrap();
        let conditions = spec.conditions_for(&spec.cells().unwrap()[0]);
        assert_eq!(conditions.get("cache").map(String::as_str), Some("cold"));
        assert_eq!(
            conditions.get("model").map(String::as_str),
            Some("devstral-q3ks")
        );
        assert_eq!(conditions.get("context").map(String::as_str), Some("4096"));
    }

    #[test]
    fn the_default_group_is_the_grid_values() {
        let spec = Spec::parse(SPEC).unwrap();
        let cell = &spec.cells().unwrap()[0];
        assert_eq!(
            spec.group_for(cell).unwrap().as_deref(),
            Some("4096_devstral-q3ks")
        );
    }

    #[test]
    fn a_group_template_is_filled_and_checked() {
        let text = SPEC.replace("[grid]", "group = \"{model}\"\n[grid]");
        let spec = Spec::parse(&text).unwrap();
        let cell = &spec.cells().unwrap()[0];
        assert_eq!(
            spec.group_for(cell).unwrap().as_deref(),
            Some("devstral-q3ks")
        );
    }

    #[test]
    fn a_spec_without_grid_has_one_cell_and_no_group() {
        let text =
            "spec = 1\nmeasurement = \"m\"\ncommand = [\"bench\"]\ntimeout = \"5s\"\nrepeat = 2\n";
        let spec = Spec::parse(text).unwrap();
        let cells = spec.cells().unwrap();
        assert_eq!(cells.len(), 1);
        assert_eq!(spec.group_for(&cells[0]).unwrap(), None);
    }

    #[test]
    fn braces_escape_and_unknown_placeholders_are_refused() {
        let text = SPEC.replace("\"--model\", \"{model}\"", "\"{{literal}}\", \"{model}\"");
        let spec = Spec::parse(&text).unwrap();
        assert_eq!(
            spec.command_for(&spec.cells().unwrap()[0]).unwrap()[1],
            "{literal}"
        );
        let text = SPEC.replace("{context}", "{contxt}");
        assert!(
            matches!(Spec::parse(&text), Err(SpecError::Placeholder(name)) if name == "contxt")
        );
    }

    #[test]
    fn a_stray_brace_is_refused() {
        for bad in ["a}b", "a{b", "{}", "{a b}"] {
            let text = SPEC.replace("\"./bench.sh\"", &format!("\"{bad}\""));
            assert!(
                matches!(Spec::parse(&text), Err(SpecError::Invalid(_))),
                "{bad} should be refused"
            );
        }
    }

    #[test]
    fn a_grid_over_the_limit_is_refused_before_it_is_built() {
        let values: Vec<String> = (0..40).map(|i| i.to_string()).collect();
        let text = SPEC.replace(
            "model = [\"devstral-q3ks\", \"qwen-q4\"]\ncontext = [4096, 8192]",
            &format!("a = [{v}]\nb = [{v}]\nc = [{v}]", v = values.join(",")),
        );
        let text = text.replace(
            "command = [\"./bench.sh\", \"--model\", \"{model}\", \"--context\", \"{context}\"]",
            "command = [\"bench\"]",
        );
        let spec = Spec::parse(&text).unwrap();
        assert_eq!(spec.cells(), Err(SpecError::TooLarge(64_000)));
    }

    #[test]
    fn a_name_both_grid_and_condition_is_refused() {
        let text = SPEC.replace(
            "conditions = { cache = \"cold\" }",
            "conditions = { model = \"x\" }",
        );
        assert_eq!(
            Spec::parse(&text),
            Err(SpecError::NameClash("model".into()))
        );
    }

    #[test]
    fn required_fields_and_ranges_are_checked() {
        let base =
            "spec = 1\nmeasurement = \"m\"\ncommand = [\"bench\"]\ntimeout = \"5s\"\nrepeat = 1\n";
        assert!(Spec::parse(base).is_ok());
        assert!(Spec::parse(&base.replace("repeat = 1", "repeat = 0")).is_err());
        assert!(Spec::parse(&base.replace("spec = 1", "spec = 2")).is_err());
        assert!(Spec::parse(&base.replace("timeout = \"5s\"", "timeout = \"0s\"")).is_err());
        assert!(Spec::parse(&base.replace("timeout = \"5s\"", "timeout = \"5\"")).is_err());
        assert!(Spec::parse(&base.replace("command = [\"bench\"]", "command = []")).is_err());
        assert!(
            Spec::parse(&base.replace("measurement = \"m\"", "measurement = \"a b\"")).is_err()
        );
        assert!(Spec::parse(&format!("{base}colour = \"red\"\n")).is_err());
        assert!(Spec::parse(&format!("{base}\n[grid]\nx = []\n")).is_err());
        assert!(Spec::parse(&format!("{base}\n[grid]\nx = [[1]]\n")).is_err());
    }

    #[test]
    fn timeouts_are_parsed_in_their_units() {
        assert_eq!(parse_timeout("500ms").unwrap(), Duration::from_millis(500));
        assert_eq!(parse_timeout("30s").unwrap(), Duration::from_secs(30));
        assert_eq!(parse_timeout("2h").unwrap(), Duration::from_secs(7200));
        assert!(parse_timeout("1d").is_err());
        assert!(parse_timeout("m").is_err());
        assert!(parse_timeout("99999999999999999999h").is_err());
    }

    #[test]
    fn the_hash_identifies_the_bytes() {
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    const SERVICE: &str = r#"
[service]
command = ["./server", "--model", "{model}"]
ready = "http://127.0.0.1:8080/health"
ready_timeout = "5m"
"#;

    fn with_service(extra: &str) -> String {
        // A table must come after the plain fields, so the service goes before the grid.
        SPEC.replace("[grid]", &format!("{}{extra}\n[grid]", SERVICE))
    }

    #[test]
    fn a_service_is_read_with_its_cell_lifetime_by_default() {
        let spec = Spec::parse(&with_service("")).expect("a valid spec");
        let service = spec.service.as_ref().expect("a service");
        assert_eq!(service.ready, "http://127.0.0.1:8080/health");
        assert_eq!(service.ready_timeout, Duration::from_secs(300));
        assert_eq!(service.lifetime, Lifetime::Cell);
    }

    #[test]
    fn the_service_command_is_filled_per_cell() {
        let spec = Spec::parse(&with_service("")).unwrap();
        let cell = &spec.cells().unwrap()[0];
        assert_eq!(
            spec.service_command_for(cell).unwrap().unwrap(),
            ["./server", "--model", "devstral-q3ks"]
        );
        let plain = Spec::parse(SPEC).unwrap();
        assert_eq!(plain.service_command_for(cell).unwrap(), None);
    }

    #[test]
    fn a_run_lifetime_is_read() {
        let text = with_service("").replace(
            "ready_timeout = \"5m\"",
            "ready_timeout = \"5m\"\nlifetime = \"run\"",
        );
        assert_eq!(
            Spec::parse(&text).unwrap().service.unwrap().lifetime,
            Lifetime::Run
        );
    }

    #[test]
    fn a_placeholder_in_the_service_command_must_name_a_grid_parameter() {
        let text = with_service("").replace("{model}\"]\nready", "{modl}\"]\nready");
        assert!(matches!(Spec::parse(&text), Err(SpecError::Placeholder(name)) if name == "modl"));
    }

    #[test]
    fn a_service_needs_a_command_a_url_and_a_time_limit() {
        let good = with_service("");
        assert!(Spec::parse(&good).is_ok());
        for (from, to) in [
            (
                "command = [\"./server\", \"--model\", \"{model}\"]",
                "command = []",
            ),
            ("http://127.0.0.1:8080/health", "ftp://127.0.0.1/health"),
            ("http://127.0.0.1:8080/health", "http://"),
            ("ready_timeout = \"5m\"", "ready_timeout = \"0s\""),
            (
                "ready_timeout = \"5m\"",
                "lifetime = \"forever\"\nready_timeout = \"5m\"",
            ),
            (
                "ready_timeout = \"5m\"",
                "ready_timeout = \"5m\"\ncolour = \"red\"",
            ),
        ] {
            assert!(
                Spec::parse(&good.replace(from, to)).is_err(),
                "{to} should be refused"
            );
        }
        let without_timeout = good.replace("ready_timeout = \"5m\"\n", "");
        assert!(
            Spec::parse(&without_timeout).is_err(),
            "a service needs a time limit"
        );
    }

    /// The schema accepts and refuses the same specs as the parser, for every one-field change of a
    /// spec. The base spec uses no placeholders, because a placeholder depends on the grid: that
    /// cross-field rule (and name clashes and the cell limit) is not in the schema. The schema says
    /// so, and [`Spec::parse`] and [`Spec::cells`] check them; unit tests cover them.
    #[test]
    fn the_schema_and_the_parser_agree_on_every_one_field_change() {
        let base_text = r#"
spec = 1
measurement = "cold-load"
command = ["./bench.sh", "--fixed"]
timeout = "10m"
repeat = 5
warmup = 1
group = "fixed"
http = "http://example.test/ready"
conditions = { cache = "cold" }

[service]
command = ["./server", "--fixed"]
ready = "http://example.test/health"
ready_timeout = "5m"
lifetime = "run"

[grid]
model = ["devstral-q3ks", "qwen-q4"]
"#;
        let validator = jsonschema::validator_for(&schema()).expect("a valid schema");
        let base: Json = toml::from_str::<toml::Table>(base_text)
            .map(|table| serde_json::to_value(table).unwrap())
            .unwrap();
        let checked = each_change(&base, |value, path, how| {
            // A change TOML cannot write (null) is not a spec, so there is nothing to compare.
            let text = toml::to_string(value).ok()?;
            let parser = Spec::parse(&text).is_ok();
            let schema = validator.is_valid(value);
            assert_eq!(
                parser, schema,
                "{how} {path:?}: parser accepts {parser}, schema accepts {schema}:\n{text}"
            );
            Some(())
        });
        assert!(checked > 100, "only {checked} changes checked");
    }
}
