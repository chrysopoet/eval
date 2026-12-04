//! Measurement specs of ledgerbook (ADR 0006): a TOML file that names a command, a grid of
//! parameters, the runs per cell and the time limit, and may name a service, a request and
//! predictions (ADR 0008, ADR 0015). This crate parses and checks a spec and expands its grid. It
//! starts nothing and stores nothing.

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

/// The method of the spec's request (ADR 0015).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
pub enum Method {
    /// A GET, with no body.
    #[default]
    #[serde(rename = "GET")]
    Get,
    /// A POST, with or without a body.
    #[serde(rename = "POST")]
    Post,
}

/// The content type of a body when the spec names none.
pub const DEFAULT_CONTENT_TYPE: &str = "application/json";

/// The request the runner sends after each command that passes, or, in a spec without a command,
/// once the service is ready (ADR 0007, ADR 0015, ADR 0017).
#[derive(Debug, Clone, PartialEq)]
pub struct HttpSpec {
    /// An `http://` or `https://` URL. It is literal: it has no placeholders.
    pub url: String,
    /// The method.
    pub method: Method,
    body: Option<BodyTemplate>,
    content_type: String,
}

/// The body as the spec writes it: `body` or `body_file`, each with placeholders.
#[derive(Debug, Clone, PartialEq)]
enum BodyTemplate {
    Text(Template),
    File(Template),
}

/// The spec's request for one cell, with its placeholders filled in. A body read from a file is
/// named by its path: whoever sends the request reads it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CellRequest {
    /// The method.
    pub method: Method,
    /// The URL.
    pub url: String,
    /// The body, when the request has one.
    pub body: Option<CellBody>,
}

/// The body of a cell's request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CellBody {
    /// Its content type, such as `application/json`.
    pub content_type: String,
    /// Where its bytes are.
    pub source: BodySource,
}

/// Where the bytes of a body are (ADR 0017).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BodySource {
    /// The text of `body`, with its placeholders filled in.
    Text(String),
    /// The path of `body_file`, with its placeholders filled in, relative to the folder the spec is
    /// run from. The file's bytes are the body.
    File(String),
}

impl CellRequest {
    /// The path of the body's file, when the body is read from one.
    pub fn body_file(&self) -> Option<&str> {
        match &self.body.as_ref()?.source {
            BodySource::File(path) => Some(path),
            BodySource::Text(_) => None,
        }
    }
}

/// A predictor: a program that prints a predicted number before a run, which the runner records
/// against an observation of the run (ADR 0015).
#[derive(Debug, Clone, PartialEq)]
pub struct PredictionSpec {
    /// The name of the recorded observation, of kind `predicted`.
    pub name: String,
    /// The observation whose value is the measured number.
    pub of: String,
    command: Vec<Template>,
    /// A JSON Pointer (RFC 6901) to the predicted number in the predictor's output.
    pub value: String,
    /// The unit of the predicted number.
    pub unit: String,
}

impl PredictionSpec {
    /// The predictor's command for one cell, with its placeholders filled in.
    pub fn command_for(&self, cell: &Cell) -> Result<Vec<String>, SpecError> {
        self.command.iter().map(|a| a.fill(cell)).collect()
    }

    /// The name of the condition that records the predictor's command: `prediction.NAME`.
    pub fn condition(&self) -> String {
        format!("{PREDICTION_CONDITION}{}", self.name)
    }
}

/// The prefix of the condition that records a predictor's command.
const PREDICTION_CONDITION: &str = "prediction.";

/// A parsed, checked spec.
#[derive(Debug, Clone, PartialEq)]
pub struct Spec {
    /// What is measured: a name.
    pub measurement: String,
    command: Option<Vec<Template>>,
    /// The time limit of each run.
    pub timeout: Duration,
    /// The number of recorded runs of each cell.
    pub repeat: u32,
    /// The number of runs of each cell that are not recorded.
    pub warmup: u32,
    group: Option<Template>,
    /// The request the runner sends after each passing command (ADR 0007, ADR 0015).
    pub http: Option<HttpSpec>,
    /// The service to run while the command is measured, if any.
    pub service: Option<ServiceSpec>,
    /// The predictors, in the order the spec gives them.
    pub predictions: Vec<PredictionSpec>,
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
    command: Option<Vec<String>>,
    timeout: String,
    repeat: u32,
    #[serde(default)]
    warmup: u32,
    group: Option<String>,
    /// Read as a value first, so the string form of ADR 0007 is refused with the table form named.
    http: Option<toml::Value>,
    service: Option<RawService>,
    #[serde(default)]
    prediction: Vec<RawPrediction>,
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

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawHttp {
    url: String,
    #[serde(default)]
    method: Method,
    body: Option<String>,
    body_file: Option<String>,
    content_type: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawPrediction {
    name: String,
    of: String,
    command: Vec<String>,
    value: String,
    unit: String,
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
        let command = match &raw.command {
            None if raw.service.is_none() => {
                return Err(invalid(
                    "command is required in a spec without a [service]".to_string(),
                ))
            }
            None => None,
            Some(command) if command.is_empty() => {
                return Err(invalid("command must name a program".to_string()))
            }
            Some(command) => Some(templates(command)?),
        };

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

        let http = raw.http.map(http_spec).transpose()?;
        let predictions = predictions(raw.prediction)?;
        let service = raw
            .service
            .map(|service| -> Result<ServiceSpec, SpecError> {
                if service.command.is_empty() {
                    return Err(invalid("service command must name a program".to_string()));
                }
                check_url("service ready", &service.ready)?;
                Ok(ServiceSpec {
                    command: templates(&service.command)?,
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
            http,
            service,
            predictions,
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
        let predictors = self
            .predictions
            .iter()
            .flat_map(|prediction| prediction.command.iter());
        let body = self
            .http
            .iter()
            .filter_map(|http| http.body.as_ref())
            .map(|body| match body {
                BodyTemplate::Text(template) | BodyTemplate::File(template) => template,
            });
        let used = self
            .command
            .iter()
            .flatten()
            .chain(service_command)
            .chain(predictors)
            .chain(body)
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

    /// The command for one cell, with its placeholders filled in, or `None` for a spec without a
    /// command, whose run is its service, its request and its predictions.
    pub fn command_for(&self, cell: &Cell) -> Result<Option<Vec<String>>, SpecError> {
        self.command
            .as_ref()
            .map(|command| command.iter().map(|argument| argument.fill(cell)).collect())
            .transpose()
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

    /// Whether the spec has a command. Without one, a run is its service, its request and its
    /// predictions.
    pub fn has_command(&self) -> bool {
        self.command.is_some()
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
            "predictions": self
                .predictions
                .iter()
                .map(|p| Ok((p.name.clone(), json!(p.command_for(cell)?))))
                .collect::<Result<serde_json::Map<String, Json>, SpecError>>()?,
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

fn templates(arguments: &[String]) -> Result<Vec<Template>, SpecError> {
    arguments
        .iter()
        .map(|argument| template(argument))
        .collect()
}

/// The `http` table. The string form of ADR 0007 is refused, and the table form named (ADR 0015).
fn http_spec(value: toml::Value) -> Result<HttpSpec, SpecError> {
    if let toml::Value::String(url) = &value {
        return Err(invalid(format!(
            "http = \"{url}\" is no longer read; write http = {{ url = \"{url}\" }}, with method, body and content_type if needed"
        )));
    }
    let raw = RawHttp::deserialize(value).map_err(|e| invalid(format!("http: {e}")))?;
    check_url("http url", &raw.url)?;
    let body = match (raw.body.as_deref(), raw.body_file.as_deref()) {
        (Some(_), Some(_)) => {
            return Err(invalid(
                "http body and body_file are two ways to give the body; set one".to_string(),
            ))
        }
        (Some(text), None) => Some(BodyTemplate::Text(template(text)?)),
        (None, Some("")) => {
            return Err(invalid("http body_file must name a file".to_string()));
        }
        (None, Some(path)) => Some(BodyTemplate::File(template(path)?)),
        (None, None) => None,
    };
    if body.is_some() && raw.method != Method::Post {
        return Err(invalid(
            "http body and body_file are only sent with method = \"POST\"".to_string(),
        ));
    }
    if raw.content_type.is_some() && body.is_none() {
        return Err(invalid(
            "http content_type is the type of a body; set body or body_file, or leave it out"
                .to_string(),
        ));
    }
    let content_type = raw
        .content_type
        .unwrap_or_else(|| DEFAULT_CONTENT_TYPE.to_string());
    if !is_header_value(&content_type) {
        return Err(invalid(format!(
            "http content_type '{content_type}' must be printable ASCII, not blank, with no space at either end"
        )));
    }
    Ok(HttpSpec {
        url: raw.url,
        method: raw.method,
        body,
        content_type,
    })
}

/// A value an HTTP header can carry as it is: printable ASCII, with no space at either end.
fn is_header_value(text: &str) -> bool {
    !text.is_empty()
        && text.bytes().all(|b| (b' '..=b'~').contains(&b))
        && !text.starts_with(' ')
        && !text.ends_with(' ')
}

/// The `[[prediction]]` tables, each checked, and checked against each other.
fn predictions(raw: Vec<RawPrediction>) -> Result<Vec<PredictionSpec>, SpecError> {
    let mut checked: Vec<PredictionSpec> = Vec::new();
    for prediction in raw {
        let name = &prediction.name;
        check_name(name).map_err(|e| invalid(format!("prediction name: {e}")))?;
        check_name(&format!("{PREDICTION_CONDITION}{name}")).map_err(|_| {
            invalid(format!(
                "prediction name '{name}' is too long: {PREDICTION_CONDITION}{name} must be a condition name"
            ))
        })?;
        check_name(&prediction.of).map_err(|e| invalid(format!("prediction '{name}' of: {e}")))?;
        if prediction.command.is_empty() {
            return Err(invalid(format!(
                "prediction '{name}': command must name a program"
            )));
        }
        if !is_pointer(&prediction.value) {
            return Err(invalid(format!(
                "prediction '{name}': value '{}' must be a JSON Pointer, such as \"/memory/total\"",
                prediction.value
            )));
        }
        if prediction.unit.trim().is_empty() {
            return Err(invalid(format!(
                "prediction '{name}': unit must not be blank"
            )));
        }
        if checked.iter().any(|other| other.name == *name) {
            return Err(invalid(format!("prediction name '{name}' is used twice")));
        }
        checked.push(PredictionSpec {
            name: prediction.name,
            of: prediction.of,
            command: templates(&prediction.command)?,
            value: prediction.value,
            unit: prediction.unit,
        });
    }
    for prediction in &checked {
        if checked.iter().any(|other| other.name == prediction.of) {
            return Err(invalid(format!(
                "prediction '{}': of names '{}', which is a prediction and not a measured number",
                prediction.name, prediction.of
            )));
        }
    }
    Ok(checked)
}

/// A JSON Pointer (RFC 6901): empty, for the whole document, or `/` and a path, in which `~` is
/// only written `~0` or `~1`.
fn is_pointer(text: &str) -> bool {
    if !(text.is_empty() || text.starts_with('/')) {
        return false;
    }
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        if c == '~' && !matches!(chars.next(), Some('0' | '1')) {
            return false;
        }
    }
    true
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
        "description": "A TOML file. `ledgerbook spec run FILE` runs it over its grid; each run is recorded. Rules across fields are checked when the spec is read and are not in this schema: placeholders name grid parameters, a grid parameter is not also a condition, the grid has at most 1000 cells, prediction names are unique and are neither an observation the runner records nor any prediction's `of`, `of` is a number this spec's runs record on this system, and the units of a prediction and its `of` are the same or both memory units.",
        "type": "object",
        "required": ["spec", "measurement", "timeout", "repeat"],
        "anyOf": [{ "required": ["command"] }, { "required": ["service"] }],
        "additionalProperties": false,
        "properties": {
            "spec": { "const": VERSION, "description": "The format version." },
            "measurement": { "type": "string", "pattern": "^[A-Za-z0-9_.-]{1,128}$" },
            "command": {
                "type": "array", "minItems": 1, "items": { "type": "string" },
                "description": "The program and its arguments; no shell. `{name}` is replaced by the cell's value of grid parameter `name`. It may be left out when the spec has a service: the run is then the service, its request and its predictions.",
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
            "http": {
                "type": "object",
                "required": ["url"],
                "additionalProperties": false,
                "description": "A request the runner sends after each command that passes, or, without a command, once the service is ready; its timings are recorded (ADR 0007, ADR 0015).",
                "properties": {
                    "url": { "type": "string", "pattern": "^https?://\\S+$", "description": "The URL; literal, no placeholders." },
                    "method": { "enum": ["GET", "POST"], "description": "GET (default) or POST." },
                    "body": { "type": "string", "description": "The body, only with POST. Placeholders as in command, so a literal brace is {{ or }}. Not with body_file." },
                    "body_file": { "type": "string", "minLength": 1, "description": "The path of a file whose bytes are the body, only with POST, relative to the folder the spec is run from. Placeholders as in command. Read when the request is sent, up to 64 MiB; a file that cannot be read, or is larger, fails the run. The path, not the contents, is recorded as the condition http_body_file (ADR 0017). Not with body." },
                    "content_type": { "type": "string", "pattern": "^[!-~]([ -~]*[!-~])?$", "description": "The type of the body; only with body or body_file. Default: application/json." },
                },
                "not": { "required": ["body", "body_file"] },
                "dependentSchemas": {
                    "content_type": { "anyOf": [{ "required": ["body"] }, { "required": ["body_file"] }] },
                    "body": { "required": ["method"], "properties": { "method": { "const": "POST" } } },
                    "body_file": { "required": ["method"], "properties": { "method": { "const": "POST" } } },
                },
            },
            "prediction": {
                "type": "array",
                "description": "Predictors (ADR 0015). Each runs before every run, prints JSON, and its number is recorded as a predicted observation against the run's value of `of`.",
                "items": {
                    "type": "object",
                    "required": ["name", "of", "command", "value", "unit"],
                    "additionalProperties": false,
                    "properties": {
                        "name": { "type": "string", "pattern": "^[A-Za-z0-9_.-]{1,117}$",
                            "description": "The recorded observation, of kind predicted. Its predictor is the condition prediction.NAME." },
                        "of": { "type": "string", "pattern": "^[A-Za-z0-9_.-]{1,128}$",
                            "description": "The observation whose value is the measured number: one the runner records, or one the command prints. A number." },
                        "command": { "type": "array", "minItems": 1, "items": { "type": "string" },
                            "description": "The predictor and its arguments; no shell. Placeholders as in command. It prints JSON on standard output." },
                        "value": { "type": "string", "pattern": "^(/([^~]|~[01])*)*$",
                            "description": "A JSON Pointer (RFC 6901) to the predicted number in the predictor's output." },
                        "unit": { "type": "string", "pattern": "\\S",
                            "description": "The unit of the predicted number. It is converted to the unit of `of` when both are memory units (bytes, KiB, MiB, GiB)." },
                    },
                },
            },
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
            spec.command_for(cell).unwrap().unwrap(),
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
            spec.command_for(&spec.cells().unwrap()[0])
                .unwrap()
                .unwrap()[1],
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
        let checked = agree_on_every_one_field_change(FULL);
        assert!(checked > 100, "only {checked} changes checked");
    }

    /// The same, for a spec whose run is its service: no command, and a GET.
    #[test]
    fn the_schema_and_the_parser_agree_on_a_spec_without_a_command() {
        let checked = agree_on_every_one_field_change(WITHOUT_COMMAND);
        assert!(checked > 50, "only {checked} changes checked");
    }

    /// The same, for a request whose body is read from a file.
    #[test]
    fn the_schema_and_the_parser_agree_on_a_body_file() {
        let checked = agree_on_every_one_field_change(WITH_BODY_FILE);
        assert!(checked > 50, "only {checked} changes checked");
        // A body and a body file together: a change no one-field change of these bases makes.
        let both = WITH_BODY_FILE.replace("body_file =", "body = \"x\"\nbody_file =");
        let validator = jsonschema::validator_for(&schema()).expect("a valid schema");
        let value = serde_json::to_value(toml::from_str::<toml::Table>(&both).unwrap()).unwrap();
        assert!(Spec::parse(&both).is_err());
        assert!(!validator.is_valid(&value));
    }

    const WITH_BODY_FILE: &str = r#"
spec = 1
measurement = "load"
command = ["./bench"]
timeout = "10m"
repeat = 1

[http]
url = "http://example.test/v1/completions"
method = "POST"
body_file = "prompts/fixed.json"
content_type = "application/json"
"#;

    const WITHOUT_COMMAND: &str = r#"
spec = 1
measurement = "load"
timeout = "10m"
repeat = 1
http = { url = "http://example.test/ready" }

[service]
command = ["./server"]
ready = "http://example.test/health"
ready_timeout = "5m"
lifetime = "run"
"#;

    const FULL: &str = r#"
spec = 1
measurement = "cold-load"
command = ["./bench.sh", "--fixed"]
timeout = "10m"
repeat = 5
warmup = 1
group = "fixed"
conditions = { cache = "cold" }

[http]
url = "http://example.test/v1/completions"
method = "POST"
body = '{{"prompt": "hello"}}'
content_type = "application/json"

[service]
command = ["./server", "--fixed"]
ready = "http://example.test/health"
ready_timeout = "5m"
lifetime = "run"

[[prediction]]
name = "memory_estimate"
of = "service_peak_memory"
command = ["./estimate", "--fixed"]
value = "/memory/total"
unit = "GiB"

[grid]
model = ["devstral-q3ks", "qwen-q4"]
"#;

    fn agree_on_every_one_field_change(base_text: &str) -> usize {
        let validator = jsonschema::validator_for(&schema()).expect("a valid schema");
        let base: Json = toml::from_str::<toml::Table>(base_text)
            .map(|table| serde_json::to_value(table).unwrap())
            .unwrap();
        each_change(&base, |value, path, how| {
            // A change TOML cannot write (null) is not a spec, so there is nothing to compare.
            let text = toml::to_string(value).ok()?;
            let parser = Spec::parse(&text).is_ok();
            let schema = validator.is_valid(value);
            assert_eq!(
                parser, schema,
                "{how} {path:?}: parser accepts {parser}, schema accepts {schema}:\n{text}"
            );
            Some(())
        })
    }

    // ---- requests, predictions and specs without a command (ADR 0015) ----

    const BASE: &str =
        "spec = 1\nmeasurement = \"m\"\ncommand = [\"bench\"]\ntimeout = \"5s\"\nrepeat = 1\n";

    fn first_cell(spec: &Spec) -> Cell {
        spec.cells().unwrap().remove(0)
    }

    #[test]
    fn an_http_table_is_a_get_by_default() {
        let spec = Spec::parse(&format!(
            "{BASE}http = {{ url = \"http://h.test/ready\" }}\n"
        ))
        .expect("a valid spec");
        let request = spec.request_for(&first_cell(&spec)).unwrap().unwrap();
        assert_eq!(
            request,
            CellRequest {
                method: Method::Get,
                url: "http://h.test/ready".into(),
                body: None,
            }
        );
    }

    #[test]
    fn a_post_has_its_body_filled_per_cell_and_json_as_its_default_type() {
        let text = format!(
            "{BASE}[http]\nurl = \"http://h.test/v1\"\nmethod = \"POST\"\nbody = '{{{{\"model\": \"{{model}}\"}}}}'\n[grid]\nmodel = [\"qwen\"]\n"
        );
        let spec = Spec::parse(&text).expect("a valid spec");
        let request = spec.request_for(&first_cell(&spec)).unwrap().unwrap();
        assert_eq!(request.method, Method::Post);
        assert_eq!(
            request.body,
            Some(CellBody {
                content_type: "application/json".into(),
                source: BodySource::Text("{\"model\": \"qwen\"}".into()),
            })
        );
        assert_eq!(request.body_file(), None);
        let typed = text.replace(
            "method = \"POST\"",
            "method = \"POST\"\ncontent_type = \"text/plain\"",
        );
        let spec = Spec::parse(&typed).unwrap();
        let request = spec.request_for(&first_cell(&spec)).unwrap().unwrap();
        assert_eq!(request.body.unwrap().content_type, "text/plain");
    }

    #[test]
    fn the_string_form_of_http_is_refused_and_the_table_form_named() {
        let error = Spec::parse(&format!("{BASE}http = \"http://h.test/ready\"\n")).unwrap_err();
        assert!(
            matches!(&error, SpecError::Invalid(detail) if detail.contains("url = ")),
            "{error}"
        );
    }

    #[test]
    fn a_request_that_is_not_well_formed_is_refused() {
        for bad in [
            "http = { url = \"ftp://h.test\" }",
            "http = { method = \"POST\" }",
            "http = { url = \"http://h.test\", method = \"PUT\" }",
            "http = { url = \"http://h.test\", body = \"x\" }",
            "http = { url = \"http://h.test\", method = \"GET\", body = \"x\" }",
            "http = { url = \"http://h.test\", method = \"POST\", content_type = \"a/b\" }",
            "http = { url = \"http://h.test\", method = \"POST\", body = \"x\", content_type = \" a\" }",
            "http = { url = \"http://h.test\", method = \"POST\", body = \"x\", content_type = \"a\\nb\" }",
            "http = { url = \"http://h.test\", colour = \"red\" }",
            "http = { url = \"http://h.test\", method = \"POST\", body = \"{nope}\" }",
            "http = { url = \"http://h.test\", method = \"POST\", body_file = \"{nope}.json\" }",
            "http = { url = \"http://h.test\", method = \"POST\", body_file = \"\" }",
        ] {
            assert!(
                Spec::parse(&format!("{BASE}{bad}\n")).is_err(),
                "{bad} should be refused"
            );
        }
    }

    #[test]
    fn a_body_file_names_its_path_with_the_cell_filled_in_and_json_as_its_default_type() {
        let text = format!(
            "{BASE}[http]\nurl = \"http://h.test/v1\"\nmethod = \"POST\"\nbody_file = \"prompts/{{context}}.json\"\n[grid]\ncontext = [4096]\n"
        );
        let spec = Spec::parse(&text).expect("a valid spec");
        let request = spec.request_for(&first_cell(&spec)).unwrap().unwrap();
        assert_eq!(
            request.body,
            Some(CellBody {
                content_type: "application/json".into(),
                source: BodySource::File("prompts/4096.json".into()),
            })
        );
        assert_eq!(request.body_file(), Some("prompts/4096.json"));
        let typed = text.replace(
            "method = \"POST\"",
            "method = \"POST\"\ncontent_type = \"text/plain\"",
        );
        let spec = Spec::parse(&typed).unwrap();
        let request = spec.request_for(&first_cell(&spec)).unwrap().unwrap();
        assert_eq!(request.body.unwrap().content_type, "text/plain");
        let unknown = text.replace("{context}", "{size}");
        assert_eq!(
            Spec::parse(&unknown).unwrap_err(),
            SpecError::Placeholder("size".into())
        );
    }

    #[test]
    fn a_body_file_with_a_body_or_without_post_is_refused() {
        for (bad, says) in [
            (
                "http = { url = \"http://h.test\", method = \"POST\", body = \"x\", body_file = \"b.json\" }",
                "set one",
            ),
            (
                "http = { url = \"http://h.test\", body_file = \"b.json\" }",
                "POST",
            ),
            (
                "http = { url = \"http://h.test\", method = \"GET\", body_file = \"b.json\" }",
                "POST",
            ),
        ] {
            let error = Spec::parse(&format!("{BASE}{bad}\n")).unwrap_err();
            assert!(
                matches!(&error, SpecError::Invalid(detail) if detail.contains(says)),
                "{bad}: {error}"
            );
        }
    }

    const PREDICTION: &str = "[[prediction]]\nname = \"estimate\"\nof = \"service_peak_memory\"\ncommand = [\"./estimate\", \"{model}\"]\nvalue = \"/memory/total\"\nunit = \"GiB\"\n";

    fn with_prediction(extra: &str) -> String {
        format!("{BASE}{PREDICTION}{extra}\n[grid]\nmodel = [\"qwen\"]\n")
    }

    #[test]
    fn a_prediction_reads_its_fields_and_fills_its_command_per_cell() {
        let spec = Spec::parse(&with_prediction("")).expect("a valid spec");
        let prediction = &spec.predictions[0];
        assert_eq!(
            (
                prediction.name.as_str(),
                prediction.of.as_str(),
                prediction.value.as_str(),
                prediction.unit.as_str()
            ),
            ("estimate", "service_peak_memory", "/memory/total", "GiB")
        );
        assert_eq!(
            prediction.command_for(&first_cell(&spec)).unwrap(),
            ["./estimate", "qwen"]
        );
        assert_eq!(prediction.condition(), "prediction.estimate");
    }

    #[test]
    fn a_prediction_that_is_not_well_formed_is_refused() {
        let good = with_prediction("");
        for (from, to) in [
            ("name = \"estimate\"", "name = \"an estimate\""),
            (
                "name = \"estimate\"",
                &format!("name = \"{}\"", "e".repeat(118)),
            ),
            ("of = \"service_peak_memory\"", "of = \"peak memory\""),
            ("of = \"service_peak_memory\"", "of = \"estimate\""),
            ("[\"./estimate\", \"{model}\"]", "[]"),
            ("{model}", "{modl}"),
            ("\"/memory/total\"", "\"memory\""),
            ("\"/memory/total\"", "\"/a~2\""),
            ("unit = \"GiB\"", "unit = \" \""),
            ("unit = \"GiB\"", "unit = \"GiB\"\ncolour = \"red\""),
        ] {
            let text = good.replace(from, to);
            assert_ne!(text, good, "{from} is in the spec");
            assert!(Spec::parse(&text).is_err(), "{to} should be refused");
        }
        let pointer = good.replace("\"/memory/total\"", "\"\"");
        assert!(
            Spec::parse(&pointer).is_ok(),
            "the empty pointer is the whole output"
        );
        let escaped = good.replace("\"/memory/total\"", "\"/a~0b/c~1d\"");
        assert!(Spec::parse(&escaped).is_ok());
    }

    #[test]
    fn prediction_names_are_unique_and_none_is_measured_by_another() {
        let twice = with_prediction(PREDICTION);
        assert!(matches!(Spec::parse(&twice), Err(SpecError::Invalid(_))));
        let other = PREDICTION
            .replace("name = \"estimate\"", "name = \"second\"")
            .replace("of = \"service_peak_memory\"", "of = \"estimate\"");
        assert!(matches!(
            Spec::parse(&with_prediction(&other)),
            Err(SpecError::Invalid(_))
        ));
        let pair = PREDICTION.replace("name = \"estimate\"", "name = \"second\"");
        assert_eq!(
            Spec::parse(&with_prediction(&pair))
                .unwrap()
                .predictions
                .len(),
            2
        );
    }

    #[test]
    fn a_spec_with_a_service_may_leave_out_its_command() {
        let text = with_service("").replace(
            "command = [\"./bench.sh\", \"--model\", \"{model}\", \"--context\", \"{context}\"]\n",
            "",
        );
        let spec = Spec::parse(&text).expect("a spec whose run is its service");
        let cell = first_cell(&spec);
        assert_eq!(spec.command_for(&cell).unwrap(), None);
        assert_eq!(spec.describe(&cell).unwrap()["command"], Json::Null);
    }

    #[test]
    fn a_spec_without_a_service_still_needs_a_command() {
        let text = BASE.replace("command = [\"bench\"]\n", "");
        let error = Spec::parse(&text).unwrap_err();
        assert!(
            matches!(&error, SpecError::Invalid(detail) if detail.contains("command")),
            "{error}"
        );
        let validator = jsonschema::validator_for(&schema()).unwrap();
        let value: Json =
            serde_json::to_value(toml::from_str::<toml::Table>(&text).unwrap()).unwrap();
        assert!(!validator.is_valid(&value), "the schema refuses it too");
    }
}
