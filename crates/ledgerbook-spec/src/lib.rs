//! Measurement specs of ledgerbook (ADR dz8c): a TOML file that names a command, a grid of
//! parameters, the runs per cell and the time limit, and may name a service, a request,
//! predictions, concurrent copies of the command and the values to read from its JSON output (ADR dz8c,
//! ADR 23x5). This crate parses and checks a spec, expands its grid, and
//! reads the values a spec names from a command's JSON output. It starts nothing and stores nothing.
//!
//! ADR dz8c lets a command print many runs, one JSON document on each line (`output = "lines"`).
//!
//! ADR yufv adds untimed steps (`setup`, `prepare`, `cleanup`), variables (`env`), named variants
//! (`[[cell]]`), the order of runs (`order`, `seed`), and conditions read at the start
//! (`[conditions_from]`, `[digests]`).

// Every public item is documented: a product that depends on ledgerbook reads this API in rustdoc.
#![warn(missing_docs)]
// The schema is one `json!` document, deeper than the macro's default limit.
#![recursion_limit = "256"]

pub mod replay;

use std::collections::BTreeMap;
use std::fmt;
use std::time::Duration;

use ledgerbook::domain::{check_name, Conditions, Direction, Observation, Value as Observed};
use serde::Deserialize;
use serde_json::{json, Value as Json};
use sha2::{Digest, Sha256};

/// The spec format version this crate reads. A spec names it in `spec = 1`.
pub const VERSION: u32 = 1;

/// The most cells a grid may have. A larger grid is refused, so a typo cannot start days of work.
pub const MAX_CELLS: usize = 1000;

/// The most copies of the command a run may start at once (ADR dz8c).
pub const MAX_COPIES: u32 = 64;

/// The name of the spec field, and of the grid parameter, that sets how many copies of the command
/// a run starts at once. It is also the condition that records it (ADR dz8c).
pub const COPIES: &str = "copies";

/// The most lines one execution of a command with `output = "lines"` may print (ADR dz8c). Past it,
/// the output stops being read.
pub const MAX_LINES: usize = 10_000;

/// The most bytes one line of a command with `output = "lines"` may hold, its newline left out
/// (ADR dz8c): 1 MiB. Past it, the output stops being read.
pub const MAX_LINE_BYTES: usize = 1 << 20;

/// What a command's standard output holds (ADR dz8c).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Output {
    /// One run, or one JSON document read by the `[[observe]]` entries (ADR dz8c).
    #[default]
    One,
    /// JSON Lines: one JSON document on each non-empty line, each read as `One` is and recorded as
    /// a run of its own.
    Lines,
    /// Not read: the command's standard output is discarded, and a run holds only what the runner
    /// records (ADR dz8c).
    None,
}

impl Output {
    /// Its name, as a spec writes it: `one`, `lines` or `none`.
    pub fn name(self) -> &'static str {
        match self {
            Self::One => "one",
            Self::Lines => "lines",
            Self::None => "none",
        }
    }
}

/// The name of the parameter whose values are the names of a spec's `[[cell]]` entries (ADR yufv).
pub const CELL: &str = "cell";

/// Condition names the runner sets for every run of a spec (ADR yufv), which a spec may not use as a
/// condition or a grid parameter.
pub const RESERVED_CONDITIONS: &[&str] = &[
    "batch",
    "order",
    "order_seed",
    "spec_sha256",
    "spec_version",
];

/// The order in which a spec runs its cells (ADR yufv), as the spec writes it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SpecOrder {
    /// Every run of a cell, then the next cell.
    #[default]
    Cells,
    /// Round after round, each round every cell once.
    Interleaved,
    /// As interleaved, each round in an order drawn from the seed; without one, the runner draws it.
    Shuffled {
        /// The seed the spec gives, if any.
        seed: Option<u64>,
    },
}

/// A spec's `[[cell]]` entry (ADR yufv): a named variant with its own command, variables, prepare
/// step and conditions.
#[derive(Debug, Clone, PartialEq)]
pub struct CellSpec {
    /// The name: the value of the parameter `cell`.
    pub name: String,
    command: Option<Vec<Template>>,
    env: Vec<(String, Template)>,
    prepare: Option<Vec<Template>>,
    /// Conditions of this cell's runs.
    pub conditions: Conditions,
}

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

/// How long a spec's service lives (ADR 23x5).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Lifetime {
    /// One service for a cell's warm-up and recorded runs.
    #[default]
    Cell,
    /// A service started and stopped around every run.
    Run,
}

/// A service the runner starts before the measured command and stops after it (ADR 23x5).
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

/// The method of the spec's request (ADR 23x5).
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
/// once the service is ready (ADR 23x5).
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

/// Where the bytes of a body are (ADR 23x5).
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
/// against an observation of the run (ADR 23x5).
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

/// Where a spec sets its copies (ADR dz8c).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Copies {
    /// `copies = N`: every cell runs N copies.
    Fixed(u32),
    /// A grid parameter named `copies`: each cell runs as many copies as its value.
    Grid,
}

/// The kind of value an `[[observe]]` entry reads, and how it is recorded (ADR dz8c).
#[derive(Debug, Clone, PartialEq)]
pub enum ObserveKind {
    /// A JSON number, recorded as a number in this unit, with this direction.
    Number {
        /// The unit of the number. Not blank.
        unit: String,
        /// Which way the number is better.
        better: Direction,
    },
    /// `true` or `false`, recorded as a flag.
    Flag,
    /// A JSON string, recorded as text.
    Text,
}

impl ObserveKind {
    /// The kind's name, as a spec writes it: `number`, `flag` or `text`.
    pub fn name(&self) -> &'static str {
        match self {
            Self::Number { .. } => "number",
            Self::Flag => "flag",
            Self::Text => "text",
        }
    }
}

/// An `[[observe]]` entry: one value of the command's JSON output, recorded as one observation
/// (ADR dz8c).
#[derive(Debug, Clone, PartialEq)]
pub struct ObserveSpec {
    /// The name of the recorded observation.
    pub name: String,
    /// A JSON Pointer (RFC 6901) into the command's standard output. Literal: no placeholders.
    pub pointer: String,
    /// What the pointer must find, and how it is recorded.
    pub kind: ObserveKind,
    /// The value the pointer must find for the run to pass (ADR dz8c). Of the entry's kind. Absent
    /// when any value of the kind passes.
    pub equals: Option<Json>,
}

/// The type of a JSON value, as an [`ObserveError`] names what a pointer found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JsonKind {
    /// `null`.
    Null,
    /// `true` or `false`.
    Flag,
    /// A number.
    Number,
    /// A string.
    Text,
    /// An array.
    Array,
    /// An object.
    Object,
}

impl JsonKind {
    fn of(value: &Json) -> JsonKind {
        match value {
            Json::Null => Self::Null,
            Json::Bool(_) => Self::Flag,
            Json::Number(_) => Self::Number,
            Json::String(_) => Self::Text,
            Json::Array(_) => Self::Array,
            Json::Object(_) => Self::Object,
        }
    }

    fn describe(self) -> &'static str {
        match self {
            Self::Null => "null",
            Self::Flag => "a flag",
            Self::Number => "a number",
            Self::Text => "a string",
            Self::Array => "an array",
            Self::Object => "an object",
        }
    }
}

/// An `[[observe]]` entry whose pointer found nothing, or a value of another kind.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unread {
    /// The entry's name.
    pub name: String,
    /// The entry's pointer.
    pub pointer: String,
    /// The kind the entry reads: `number`, `flag` or `text`.
    pub wanted: &'static str,
    /// What the pointer found: `None` when it found nothing.
    pub found: Option<JsonKind>,
}

/// Why a command's output did not give every value its spec's `[[observe]]` entries name. A run
/// whose output gives this does not pass (ADR dz8c).
#[derive(Debug, Clone, PartialEq)]
pub enum ObserveError {
    /// The output is not a JSON document. The detail is the JSON reader's, for people.
    NotJson(String),
    /// Each entry whose pointer found nothing or a value of another kind, in the spec's order.
    Unread(Vec<Unread>),
    /// Each entry whose pointer found a value of its kind that is not the `equals` value it names
    /// (ADR dz8c), in the spec's order.
    Mismatch(Vec<Mismatch>),
}

/// An `[[observe]]` entry whose pointer found a value other than its `equals` value (ADR dz8c).
#[derive(Debug, Clone, PartialEq)]
pub struct Mismatch {
    /// The entry's name.
    pub name: String,
    /// The entry's pointer.
    pub pointer: String,
    /// The value the entry names.
    pub expected: Json,
    /// The value the pointer found.
    pub found: Json,
}

impl fmt::Display for ObserveError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotJson(detail) => write!(f, "its output is not JSON: {detail}"),
            Self::Unread(unread) => {
                let each: Vec<String> = unread
                    .iter()
                    .map(|u| match u.found {
                        None => format!(
                            "'{}' found nothing where observe '{}' reads a {}",
                            u.pointer, u.name, u.wanted
                        ),
                        Some(found) => format!(
                            "'{}' found {} where observe '{}' reads a {}",
                            u.pointer,
                            found.describe(),
                            u.name,
                            u.wanted
                        ),
                    })
                    .collect();
                write!(f, "its output: {}", each.join("; "))
            }
            Self::Mismatch(mismatches) => {
                let each: Vec<String> = mismatches
                    .iter()
                    .map(|m| {
                        format!(
                            "'{}' is {} where observe '{}' must be {}",
                            m.pointer, m.found, m.name, m.expected
                        )
                    })
                    .collect();
                write!(f, "its output: {}", each.join("; "))
            }
        }
    }
}

impl std::error::Error for ObserveError {}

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
    /// The request the runner sends after each passing command (ADR 23x5).
    pub http: Option<HttpSpec>,
    /// The service to run while the command is measured, if any.
    pub service: Option<ServiceSpec>,
    /// The predictors, in the order the spec gives them.
    pub predictions: Vec<PredictionSpec>,
    copies: Option<Copies>,
    /// What the command's standard output holds: one run, or one on each line (ADR dz8c).
    pub output: Output,
    /// The values read from the command's JSON output, in the order the spec gives them (ADR dz8c).
    /// When there are any, the output is read as any JSON document and not as a run.
    pub observe: Vec<ObserveSpec>,
    /// Facts that hold for every run of the spec.
    pub conditions: Conditions,
    /// The parameters, in name order, each with its values in the order given. With `[[cell]]`
    /// entries, it has the parameter `cell`, whose values are their names.
    pub grid: Vec<(String, Vec<Value>)>,
    setup: Option<Vec<Template>>,
    prepare: Option<Vec<Template>>,
    cleanup: Option<Vec<Template>>,
    env: Vec<(String, Template)>,
    /// The `[[cell]]` entries, in the order the spec gives them.
    pub cell_specs: Vec<CellSpec>,
    /// The order of runs.
    pub order: SpecOrder,
    /// Conditions read at the start from commands' output: the name, and the command.
    pub conditions_from: Vec<(String, Vec<String>)>,
    /// Conditions read at the start from files' SHA-256: the name (the condition is
    /// `<name>_sha256`), and the path.
    pub digests: Vec<(String, String)>,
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
    /// No cell has this name: the name, and the names that cells have, sorted.
    NoSuchCell(String, Vec<String>),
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
            Self::NoSuchCell(name, known) => {
                let known = if known.is_empty() {
                    "none".to_string()
                } else {
                    known.join(", ")
                };
                write!(f, "no cell is named '{name}'; the cells are named: {known}")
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
    /// Read as a value first, so the string form of ADR 23x5 is refused with the table form named.
    http: Option<toml::Value>,
    service: Option<RawService>,
    #[serde(default)]
    prediction: Vec<RawPrediction>,
    copies: Option<i64>,
    #[serde(default)]
    output: Output,
    #[serde(default)]
    observe: Vec<RawObserve>,
    #[serde(default)]
    conditions: BTreeMap<String, String>,
    #[serde(default)]
    grid: BTreeMap<String, Vec<toml::Value>>,
    setup: Option<Vec<String>>,
    prepare: Option<Vec<String>>,
    cleanup: Option<Vec<String>>,
    #[serde(default)]
    env: BTreeMap<String, String>,
    #[serde(default)]
    cell: Vec<RawCell>,
    order: Option<RawOrder>,
    seed: Option<u64>,
    #[serde(default)]
    conditions_from: BTreeMap<String, Vec<String>>,
    #[serde(default)]
    digests: BTreeMap<String, String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawCell {
    name: String,
    command: Option<Vec<String>>,
    #[serde(default)]
    env: BTreeMap<String, String>,
    prepare: Option<Vec<String>>,
    #[serde(default)]
    conditions: BTreeMap<String, String>,
}

#[derive(Deserialize, Clone, Copy)]
#[serde(rename_all = "lowercase")]
enum RawOrder {
    Cells,
    Interleaved,
    Shuffled,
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

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawObserve {
    name: String,
    pointer: String,
    #[serde(default)]
    kind: RawKind,
    unit: Option<String>,
    better: Option<RawBetter>,
    equals: Option<Json>,
}

#[derive(Deserialize, Default, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
enum RawKind {
    #[default]
    Number,
    Flag,
    Text,
}

#[derive(Deserialize, Clone, Copy)]
#[serde(rename_all = "lowercase")]
enum RawBetter {
    Lower,
    Higher,
    None,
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
        let every_cell_has_a_command =
            !raw.cell.is_empty() && raw.cell.iter().all(|cell| cell.command.is_some());
        let command = match &raw.command {
            None if raw.service.is_none() && !every_cell_has_a_command => return Err(invalid(
                "command is required in a spec without a [service], unless every [[cell]] has one"
                    .to_string(),
            )),
            None => None,
            Some(command) if command.is_empty() => {
                return Err(invalid("command must name a program".to_string()))
            }
            Some(command) => Some(templates(command)?),
        };

        let mut grid = Vec::new();
        for reserved in RESERVED_CONDITIONS {
            if raw.grid.contains_key(*reserved)
                || raw.conditions.contains_key(*reserved)
                || raw.conditions_from.contains_key(*reserved)
            {
                return Err(invalid(format!(
                    "'{reserved}' is a condition the runner sets; use another name"
                )));
            }
        }
        if !raw.cell.is_empty() && raw.grid.contains_key(CELL) {
            return Err(invalid(
                "a grid parameter named cell and [[cell]] entries; the cells are the parameter cell"
                    .to_string(),
            ));
        }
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
            if name == COPIES {
                for value in &values {
                    copies_value(value)?;
                }
            }
            grid.push((name.clone(), values));
        }
        for key in raw.conditions.keys() {
            check_name(key).map_err(|e| invalid(format!("condition: {e}")))?;
        }

        let copies = match (raw.copies, raw.grid.contains_key(COPIES)) {
            (Some(_), true) => {
                return Err(invalid(
                    "copies is set both as a number and as a grid parameter; set one".to_string(),
                ))
            }
            (Some(number), false) => Some(Copies::Fixed(copies_value(&Value::Int(number))?)),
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
                    return Err(invalid(format!(
                        "a spec with copies has no {what}; each would need its own rule for several copies"
                    )));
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
                    return Err(invalid(format!(
                        "output = \"lines\" and {what}: {what} gives meaning to one execution, one run; use output = \"one\""
                    )));
                }
            }
        }
        if matches!(copies, Some(Copies::Fixed(_))) && raw.conditions.contains_key(COPIES) {
            return Err(invalid(
                "copies is recorded as a condition of every run; leave it out of conditions"
                    .to_string(),
            ));
        }
        let http = raw.http.map(http_spec).transpose()?;
        let predictions = predictions(raw.prediction)?;
        let observe = observe_entries(raw.observe, &predictions)?;
        if raw.output == Output::None && !observe.is_empty() {
            return Err(invalid(
                "output = \"none\" and [[observe]]: the entries would read an output that is not read; use output = \"one\""
                    .to_string(),
            ));
        }
        if !observe.is_empty() && command.is_none() && !every_cell_has_a_command {
            return Err(invalid(
                "[[observe]] reads the command's output, and the spec has no command".to_string(),
            ));
        }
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
        let step =
            |field: &str, argv: &Option<Vec<String>>| -> Result<Option<Vec<Template>>, SpecError> {
                match argv {
                    None => Ok(None),
                    Some(argv) if argv.is_empty() => {
                        Err(invalid(format!("{field} must name a program")))
                    }
                    Some(argv) => Ok(Some(templates(argv)?)),
                }
            };
        let setup = step("setup", &raw.setup)?;
        if setup.iter().flatten().any(|t| t.params().next().is_some()) {
            return Err(invalid(
                "setup runs once for the spec, so it has no placeholders".to_string(),
            ));
        }
        let prepare = step("prepare", &raw.prepare)?;
        let cleanup = step("cleanup", &raw.cleanup)?;
        let env = env_entries(&raw.env)?;
        let mut cell_specs: Vec<CellSpec> = Vec::new();
        for cell in &raw.cell {
            check_name(&cell.name).map_err(|e| invalid(format!("cell name: {e}")))?;
            if cell_specs.iter().any(|c| c.name == cell.name) {
                return Err(invalid(format!("two cells are named '{}'", cell.name)));
            }
            for key in cell.conditions.keys() {
                check_name(key).map_err(|e| invalid(format!("condition of a cell: {e}")))?;
                if RESERVED_CONDITIONS.contains(&key.as_str())
                    || raw.grid.contains_key(key)
                    || key == CELL
                    || (copies.is_some() && key == COPIES)
                    || raw.conditions_from.contains_key(key)
                {
                    return Err(SpecError::NameClash(key.clone()));
                }
            }
            cell_specs.push(CellSpec {
                name: cell.name.clone(),
                command: step(
                    &format!("the command of cell '{}'", cell.name),
                    &cell.command,
                )?,
                env: env_entries(&cell.env)?,
                prepare: step(
                    &format!("the prepare of cell '{}'", cell.name),
                    &cell.prepare,
                )?,
                conditions: cell.conditions.clone().into_iter().collect(),
            });
        }
        if !cell_specs.is_empty() {
            if raw.conditions.contains_key(CELL) {
                return Err(SpecError::NameClash(CELL.to_string()));
            }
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
                return Err(invalid("seed is only for order = \"shuffled\"".to_string()))
            }
        };
        if order != SpecOrder::Cells
            && service
                .as_ref()
                .is_some_and(|s| s.lifetime == Lifetime::Cell)
        {
            return Err(invalid(
                "a service with lifetime = \"cell\" lives for a cell's runs, which need order = \"cells\"; use lifetime = \"run\""
                    .to_string(),
            ));
        }
        let empty_cell = Cell { params: Vec::new() };
        let mut conditions_from = Vec::new();
        for (name, argv) in &raw.conditions_from {
            check_name(name).map_err(|e| invalid(format!("conditions_from: {e}")))?;
            if argv.is_empty() {
                return Err(invalid(format!(
                    "conditions_from.{name} must name a program"
                )));
            }
            if raw.conditions.contains_key(name)
                || raw.grid.contains_key(name)
                || (!cell_specs.is_empty() && name == CELL)
                || (copies.is_some() && name == COPIES)
                || cell_specs.iter().any(|c| c.conditions.contains_key(name))
            {
                return Err(SpecError::NameClash(name.clone()));
            }
            let parsed = templates(argv)?;
            if parsed.iter().any(|t| t.params().next().is_some()) {
                return Err(invalid(format!(
                    "conditions_from.{name} runs once for the spec, so it has no placeholders"
                )));
            }
            let unescaped = parsed
                .iter()
                .map(|t| t.fill(&empty_cell))
                .collect::<Result<Vec<_>, _>>()?;
            conditions_from.push((name.clone(), unescaped));
        }
        let mut digests = Vec::new();
        for (name, path) in &raw.digests {
            let key = format!("{name}_sha256");
            check_name(&key).map_err(|e| invalid(format!("digests: {e}")))?;
            if path.is_empty() {
                return Err(invalid(format!("digests.{name} names no file")));
            }
            if RESERVED_CONDITIONS.contains(&key.as_str()) {
                return Err(invalid(format!(
                    "'{key}' is a condition the runner sets; use another name"
                )));
            }
            if raw.conditions.contains_key(&key)
                || raw.grid.contains_key(&key)
                || raw.conditions_from.contains_key(&key)
                || (!cell_specs.is_empty() && key == CELL)
                || (copies.is_some() && key == COPIES)
                || cell_specs.iter().any(|c| c.conditions.contains_key(&key))
            {
                return Err(SpecError::NameClash(key));
            }
            digests.push((name.clone(), path.clone()));
        }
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
            copies,
            output: raw.output,
            observe,
            conditions: raw.conditions.into_iter().collect(),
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
        let in_cells = self.cell_specs.iter().flat_map(|cell| {
            cell.command
                .iter()
                .flatten()
                .chain(cell.prepare.iter().flatten())
                .chain(cell.env.iter().map(|(_, value)| value))
        });
        let used = self
            .command
            .iter()
            .flatten()
            .chain(self.prepare.iter().flatten())
            .chain(self.cleanup.iter().flatten())
            .chain(self.env.iter().map(|(_, value)| value))
            .chain(in_cells)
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

    /// Reads the values the spec's `[[observe]]` entries name from a command's standard output, a
    /// JSON document, as one observation each, in the spec's order (ADR dz8c). Every pointer must
    /// find a value of its entry's kind; the error names each one that does not.
    pub fn read_observations(&self, stdout: &[u8]) -> Result<Vec<Observation>, ObserveError> {
        let output: Json = serde_json::from_slice(stdout)
            .map_err(|error| ObserveError::NotJson(error.to_string()))?;
        let mut observations = Vec::new();
        let mut unread = Vec::new();
        let mut mismatches = Vec::new();
        for entry in &self.observe {
            let found = output.pointer(&entry.pointer);
            if let (Some(expected), Some(found)) = (&entry.equals, found) {
                if !same_value(found, expected) && kind_matches(&entry.kind, found) {
                    mismatches.push(Mismatch {
                        name: entry.name.clone(),
                        pointer: entry.pointer.clone(),
                        expected: expected.clone(),
                        found: found.clone(),
                    });
                    continue;
                }
            }
            let value = match (&entry.kind, found) {
                (ObserveKind::Number { unit, better }, Some(Json::Number(number))) => {
                    number.as_f64().map(|value| Observed::Number {
                        value,
                        unit: unit.clone(),
                        better: *better,
                    })
                }
                (ObserveKind::Flag, Some(Json::Bool(flag))) => Some(Observed::Flag(*flag)),
                (ObserveKind::Text, Some(Json::String(text))) => Some(Observed::Text(text.clone())),
                _ => None,
            };
            match value {
                Some(value) => observations.push(Observation {
                    name: entry.name.clone(),
                    value,
                }),
                None => unread.push(Unread {
                    name: entry.name.clone(),
                    pointer: entry.pointer.clone(),
                    wanted: entry.kind.name(),
                    found: found.map(JsonKind::of),
                }),
            }
        }
        if !unread.is_empty() {
            return Err(ObserveError::Unread(unread));
        }
        if !mismatches.is_empty() {
            return Err(ObserveError::Mismatch(mismatches));
        }
        Ok(observations)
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

/// The SHA-256 of a spec's bytes, in lower-case hex. It identifies the spec a run came from.
pub fn sha256_hex(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

/// Streams a reader through SHA-256 in constant memory and returns the digest in lower-case hex.
pub fn sha256_reader(reader: &mut dyn std::io::Read) -> std::io::Result<String> {
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = reader.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(format!("{:x}", hasher.finalize()))
}

fn invalid(detail: String) -> SpecError {
    SpecError::Invalid(detail)
}

/// The variables of an `env` table: a name of letters, digits and `_` that does not start with a
/// digit, and a value that may hold placeholders.
fn env_entries(env: &BTreeMap<String, String>) -> Result<Vec<(String, Template)>, SpecError> {
    env.iter()
        .map(|(name, value)| {
            let well_formed = !name.is_empty()
                && !name.starts_with(|c: char| c.is_ascii_digit())
                && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
            if !well_formed {
                return Err(invalid(format!(
                    "env: '{name}' is not a variable name (letters, digits and _, not first a digit)"
                )));
            }
            Ok((name.clone(), template(value)?))
        })
        .collect()
}

fn templates(arguments: &[String]) -> Result<Vec<Template>, SpecError> {
    arguments
        .iter()
        .map(|argument| template(argument))
        .collect()
}

/// The `http` table. The string form is refused, and the table form named (ADR 23x5).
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

/// The number of copies a value names: a whole number from 1 to [`MAX_COPIES`].
fn copies_value(value: &Value) -> Result<u32, SpecError> {
    match value {
        Value::Int(number) => u32::try_from(*number)
            .ok()
            .filter(|copies| (1..=MAX_COPIES).contains(copies))
            .ok_or_else(|| {
                invalid(format!(
                    "copies = {number} is out of range; it must be a whole number from 1 to {MAX_COPIES}"
                ))
            }),
        other => Err(invalid(format!(
            "copies '{}' must be a whole number from 1 to {MAX_COPIES}",
            other.render()
        ))),
    }
}

/// The `[[observe]]` tables, each checked, and checked against each other and the predictions. That
/// a name is not one the runner records is checked by the runner, which owns that table.
fn observe_entries(
    raw: Vec<RawObserve>,
    predictions: &[PredictionSpec],
) -> Result<Vec<ObserveSpec>, SpecError> {
    let mut checked: Vec<ObserveSpec> = Vec::new();
    for entry in raw {
        let name = &entry.name;
        check_name(name).map_err(|e| invalid(format!("observe name: {e}")))?;
        if checked.iter().any(|other| other.name == *name) {
            return Err(invalid(format!("observe name '{name}' is used twice")));
        }
        if predictions.iter().any(|p| p.name == *name) {
            return Err(invalid(format!(
                "observe name '{name}' is also the name of a prediction"
            )));
        }
        if !is_pointer(&entry.pointer) {
            return Err(invalid(format!(
                "observe '{name}': pointer '{}' must be a JSON Pointer, such as \"/memory/peak\"",
                entry.pointer
            )));
        }
        let kind = match (entry.kind, entry.unit, entry.better) {
            (RawKind::Number, None, _) => {
                return Err(invalid(format!(
                    "observe '{name}': a number needs a unit, such as unit = \"ms\""
                )))
            }
            (RawKind::Number, Some(unit), _) if unit.trim().is_empty() => {
                return Err(invalid(format!("observe '{name}': unit must not be blank")))
            }
            (RawKind::Number, Some(unit), better) => ObserveKind::Number {
                unit,
                better: match better {
                    Some(RawBetter::Lower) => Direction::LowerIsBetter,
                    Some(RawBetter::Higher) => Direction::HigherIsBetter,
                    Some(RawBetter::None) | None => Direction::NoPreference,
                },
            },
            (RawKind::Flag | RawKind::Text, Some(_), _)
            | (RawKind::Flag | RawKind::Text, _, Some(_)) => {
                return Err(invalid(format!(
                    "observe '{name}': unit and better are for a number; a flag or text has neither"
                )))
            }
            (RawKind::Flag, None, None) => ObserveKind::Flag,
            (RawKind::Text, None, None) => ObserveKind::Text,
        };
        let equals = match (&entry.equals, &kind) {
            (None, _) => None,
            (Some(Json::Number(_)), ObserveKind::Number { .. })
            | (Some(Json::Bool(_)), ObserveKind::Flag)
            | (Some(Json::String(_)), ObserveKind::Text) => entry.equals.clone(),
            (Some(_), _) => {
                return Err(invalid(format!(
                    "observe '{name}': equals must be a {}, as the kind says",
                    match kind {
                        ObserveKind::Number { .. } => "number",
                        ObserveKind::Flag => "true or false",
                        ObserveKind::Text => "string",
                    }
                )))
            }
        };
        checked.push(ObserveSpec {
            name: entry.name,
            pointer: entry.pointer,
            kind,
            equals,
        });
    }
    Ok(checked)
}

/// Whether a JSON value is of an observe entry's kind. A number is compared as a number, so `0`
/// and `0.0` are the same value (ADR dz8c).
fn kind_matches(kind: &ObserveKind, value: &Json) -> bool {
    matches!(
        (kind, value),
        (ObserveKind::Number { .. }, Json::Number(_))
            | (ObserveKind::Flag, Json::Bool(_))
            | (ObserveKind::Text, Json::String(_))
    )
}

/// Whether two JSON values are the same, with numbers compared as numbers (ADR dz8c).
fn same_value(a: &Json, b: &Json) -> bool {
    match (a, b) {
        (Json::Number(x), Json::Number(y)) => x.as_f64() == y.as_f64(),
        _ => a == b,
    }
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

/// How a template holds a brace of its own, said by every error about a brace.
const LITERAL_BRACE: &str = "a literal brace is written {{ or }}";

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
                            return Err(invalid(format!(
                                "'{text}' has a '{{' without its '}}'; {LITERAL_BRACE}"
                            )))
                        }
                    }
                }
                check_name(&name).map_err(|_| {
                    invalid(format!(
                        "'{{{name}}}' is not a placeholder name; {LITERAL_BRACE}"
                    ))
                })?;
                if !fixed.is_empty() {
                    parts.push(Part::Text(std::mem::take(&mut fixed)));
                }
                parts.push(Part::Param(name));
            }
            '}' => {
                return Err(invalid(format!(
                    "'{text}' has a '}}' without its '{{'; {LITERAL_BRACE}"
                )))
            }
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
        "description": "A TOML file. `ledgerbook spec run FILE` runs it over its grid; each run is recorded. Rules across fields are checked when the spec is read and are not in this schema: placeholders name grid parameters, batch, order and order_seed are neither a condition nor a grid parameter, a cell's name is used once and a condition of a cell is not a grid parameter, conditions_from and digests names are not conditions or grid parameters, a service of lifetime cell needs order cells, a grid parameter is not also a condition, the grid has at most 1000 cells, prediction names are unique and are neither an observation the runner records nor any prediction's `of`, `of` is a number this spec's runs record on this system, the units of a prediction and its `of` are the same or both memory units, and observe names are unique and are neither an observation the runner records nor a prediction's name (with copies, nor is NAME_median, NAME_max or NAME_sum of a number).",
        "type": "object",
        "required": ["spec", "measurement", "timeout", "repeat"],
        "anyOf": [{ "required": ["command"] }, { "required": ["service"] }, { "required": ["cell"], "properties": { "cell": { "items": { "required": ["command"] } } } }],
        "allOf": [
            { "not": { "required": ["copies", "grid"], "properties": { "grid": { "required": [COPIES] } } } },
            {
                "if": { "required": ["output"], "properties": { "output": { "const": "lines" } } },
                "then": {
                    "not": { "anyOf": [{ "required": ["copies"] }, { "required": ["service"], "properties": { "service": { "required": ["lifetime"], "properties": { "lifetime": { "const": "run" } } } } }, { "required": ["http"] }, { "required": ["prediction"] }, { "required": ["grid"], "properties": { "grid": { "required": [COPIES] } } }] },
                },
            },
            {
                "if": { "required": ["output"], "properties": { "output": { "const": "none" } } },
                "then": { "not": { "required": ["observe"], "properties": { "observe": { "minItems": 1 } } } },
            },
            {
                "if": { "required": ["grid"], "properties": { "grid": { "required": [COPIES] } } },
                "then": { "not": { "anyOf": [{ "required": ["service"] }, { "required": ["http"] }, { "required": ["prediction"] }] } },
            },
        ],
        "dependentSchemas": {
            "copies": {
                "not": { "anyOf": [{ "required": ["service"] }, { "required": ["http"] }, { "required": ["prediction"] }] },
                "properties": { "conditions": { "not": { "required": [COPIES] } } },
            },
            "observe": { "anyOf": [{ "required": ["command"] }, { "required": ["cell"], "properties": { "cell": { "items": { "required": ["command"] } } } }] },
            "seed": { "required": ["order"], "properties": { "order": { "const": "shuffled" } } },
        },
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
                "description": "A service the runner starts before the command and stops after it (ADR 23x5). It must stay in the foreground.",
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
                "description": "A request the runner sends after each command that passes, or, without a command, once the service is ready; its timings are recorded (ADR 23x5, ADR 23x5).",
                "properties": {
                    "url": { "type": "string", "pattern": "^https?://\\S+$", "description": "The URL; literal, no placeholders." },
                    "method": { "enum": ["GET", "POST"], "description": "GET (default) or POST." },
                    "body": { "type": "string", "description": "The body, only with POST. Placeholders as in command, so a literal brace is {{ or }}. Not with body_file." },
                    "body_file": { "type": "string", "minLength": 1, "description": "The path of a file whose bytes are the body, only with POST, relative to the folder the spec is run from. Placeholders as in command. Read when the request is sent, up to 64 MiB; a file that cannot be read, or is larger, fails the run. The path, not the contents, is recorded as the condition http_body_file (ADR 23x5). Not with body." },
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
                "description": "Predictors (ADR 23x5). Each runs before every run, prints JSON, and its number is recorded as a predicted observation against the run's value of `of`.",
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
            "copies": {
                "type": "integer", "minimum": 1, "maximum": MAX_COPIES,
                "description": "How many copies of the command each run starts at once, released together (ADR dz8c). One run is recorded for them, and copies is a condition of it. Not with a grid parameter named copies, a service, http or a prediction; copies is not also a condition.",
            },
            "output": {
                "enum": ["one", "lines", "none"],
                "description": format!("What the command prints on standard output (ADR dz8c). none: it is not read but discarded; a run passes when the command exits 0 in time, and holds only what the runner records (wall_time, peak_memory, completed, and an http request's timings); not with [[observe]]. one (default): one run, or one JSON document for the [[observe]] entries. lines: JSON Lines, one such document on each non-empty line, each recorded as a run of its own as soon as it is read (with a service of lifetime cell, once the cell's service has stopped, so that each carries its peak memory), with the cell's group and conditions and the batch; recorded_at_ms is when the line was read unless the line gives its own. A line that is not valid JSON, or in which a pointer finds no value of its kind, is a run that did not pass, and the lines after it are still read. A command that exits other than 0, or runs past its time limit, adds one run that did not pass; the runs before it stay, also when it is interrupted. A prepare or cleanup that fails, and a command that prints no line, add one such run too. repeat and warmup count executions; warm-up lines are not recorded; prepare and cleanup run once per execution. No wall_time or peak_memory is recorded: they belong to the process, not to one run. At most {MAX_LINES} lines per execution and {MAX_LINE_BYTES} bytes per line; past either, the output stops being read and one run that did not pass names the limit. Not with copies, a service of lifetime run, http or a prediction. With a service of lifetime cell, one service serves the cell's lines, and its peak memory is recorded on each."),
            },
            "observe": {
                "type": "array",
                "description": "Values read from the command's standard output, a JSON document of any shape (ADR dz8c). With them, the output is not read as a run. A run passes only when the command exits 0 in time, its output is JSON, every pointer finds a value of its entry's kind, and each entry with equals finds that value (ADR dz8c). Not without a command.",
                "items": {
                    "type": "object",
                    "required": ["name", "pointer"],
                    "additionalProperties": false,
                    "properties": {
                        "name": { "type": "string", "pattern": "^[A-Za-z0-9_.-]{1,128}$",
                            "description": "The recorded observation." },
                        "pointer": { "type": "string", "pattern": "^(/([^~]|~[01])*)*$",
                            "description": "A JSON Pointer (RFC 6901) into the command's output, such as \"/memory/peak\"; \"\" is the whole output. Literal: no placeholders." },
                        "kind": { "enum": ["number", "flag", "text"],
                            "description": "number (default): a JSON number. flag: true or false. text: a string." },
                        "unit": { "type": "string", "pattern": "\\S", "description": "The unit of a number. Required for a number; not for a flag or text." },
                        "better": { "enum": ["lower", "higher", "none"], "description": "Which way a number is better. Default none. Not for a flag or text." },
                        "equals": { "anyOf": [{ "type": "number" }, { "type": "boolean" }, { "type": "string" }],
                            "description": "The value the pointer must find for the run to pass: a number for a number, true or false for a flag, a string for text. Default: any value of the kind." },
                    },
                    "if": { "required": ["kind"], "properties": { "kind": { "enum": ["flag", "text"] } } },
                    "then": { "not": { "anyOf": [{ "required": ["unit"] }, { "required": ["better"] }] } },
                    "else": { "required": ["unit"] },
                    "allOf": [
                        { "if": { "required": ["kind"], "properties": { "kind": { "const": "flag" } } },
                          "then": { "properties": { "equals": { "type": "boolean" } } } },
                        { "if": { "required": ["kind"], "properties": { "kind": { "const": "text" } } },
                          "then": { "properties": { "equals": { "type": "string" } } } },
                        { "if": { "not": { "required": ["kind"], "properties": { "kind": { "enum": ["flag", "text"] } } } },
                          "then": { "properties": { "equals": { "type": "number" } } } },
                    ],
                },
            },
            "group": { "type": "string", "pattern": "^([A-Za-z0-9_.-]|\\{[A-Za-z0-9_.-]+\\})+$", "description": "An explicit template overrides the default group. Join grid values with `_` or use the measurement name when there are no parameters." },
            "setup": { "type": "array", "minItems": 1, "items": { "type": "string", "pattern": "^([^{}]|\\{\\{|\\}\\})*$" },
                "description": "A command run once, before the first run, and not timed (ADR yufv). No placeholders. A setup that fails stops the spec with setup_failed." },
            "prepare": { "type": "array", "minItems": 1, "items": { "type": "string" },
                "description": "A command run before every run, warm-up runs included, and not timed (ADR yufv). Placeholders as in command. One that fails makes its run not pass." },
            "cleanup": { "type": "array", "minItems": 1, "items": { "type": "string" },
                "description": "A command run after every run, completed or not, and not timed (ADR yufv). Placeholders as in command. One that fails makes its run not completed." },
            "env": {
                "type": "object", "additionalProperties": { "type": "string" },
                "propertyNames": { "pattern": "^[A-Za-z_][A-Za-z0-9_]*$" },
                "description": "Variables given to the command, prepare and cleanup (ADR yufv). Values may hold placeholders. A cell's env wins.",
            },
            "cell": {
                "type": "array", "minItems": 1,
                "description": "Named variants (ADR yufv): each name is a value of the parameter `cell`, usable as {cell} and in the default group; with a grid, crossed with it. A cell may have its own command, env, prepare and conditions. Names are unique; a grid parameter named cell is not allowed with them.",
                "items": {
                    "type": "object", "required": ["name"], "additionalProperties": false,
                    "properties": {
                        "name": { "type": "string", "pattern": "^[A-Za-z0-9_.-]{1,128}$" },
                        "command": { "type": "array", "minItems": 1, "items": { "type": "string" }, "description": "The cell's command, in place of the spec's." },
                        "env": { "type": "object", "additionalProperties": { "type": "string" }, "propertyNames": { "pattern": "^[A-Za-z_][A-Za-z0-9_]*$" } },
                        "prepare": { "type": "array", "minItems": 1, "items": { "type": "string" }, "description": "The cell's prepare, in place of the spec's." },
                        "conditions": { "type": "object", "additionalProperties": { "type": "string" }, "propertyNames": { "pattern": "^[A-Za-z0-9_.-]{1,128}$" } },
                    },
                },
            },
            "order": { "enum": ["cells", "interleaved", "shuffled"],
                "description": "cells (default): every run of a cell, then the next. interleaved: round after round, each round every cell once. shuffled: as interleaved, each round in an order drawn from the seed (ADR yufv). Recorded as the condition order. Not interleaved or shuffled with a service of lifetime cell." },
            "seed": { "type": "integer", "minimum": 0, "description": "The seed of a shuffled order; without it the runner draws one. Recorded as the condition order_seed. Only with order = \"shuffled\"." },
            "conditions_from": {
                "type": "object", "propertyNames": { "pattern": "^[A-Za-z0-9_.-]{1,128}$" },
                "additionalProperties": { "type": "array", "minItems": 1, "items": { "type": "string", "pattern": "^([^{}]|\\{\\{|\\}\\})*$" } },
                "description": "Conditions read once at the start (ADR yufv): each command's standard output, trimmed, is the value of the condition of its name. No placeholders. One that fails stops the spec with setup_failed.",
            },
            "digests": {
                "type": "object", "propertyNames": { "pattern": "^[A-Za-z0-9_.-]{1,121}$" },
                "additionalProperties": { "type": "string", "minLength": 1 },
                "description": "Files whose SHA-256 is read at the start (ADR yufv): the condition NAME_sha256 for each. A file that cannot be read stops the spec with setup_failed.",
            },
            "conditions": {
                "type": "object", "additionalProperties": { "type": "string" },
                "propertyNames": { "pattern": "^[A-Za-z0-9_.-]{1,128}$" },
                "description": "Facts that hold for every run.",
            },
            "grid": {
                "type": "object",
                "propertyNames": { "pattern": "^[A-Za-z0-9_.-]{1,128}$" },
                "properties": {
                    COPIES: { "type": "array", "minItems": 1, "items": { "type": "integer", "minimum": 1, "maximum": MAX_COPIES },
                        "description": "A grid parameter named copies sets the copies of each cell, as the spec's copies does (ADR dz8c)." },
                },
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
    fn a_gridless_cell_uses_the_measurement_unless_a_group_is_set() {
        let text =
            "spec = 1\nmeasurement = \"m\"\ncommand = [\"bench\"]\ntimeout = \"5s\"\nrepeat = 2\n";
        let spec = Spec::parse(text).unwrap();
        let cells = spec.cells().unwrap();
        assert_eq!(cells.len(), 1);
        assert_eq!(spec.group_for(&cells[0]).unwrap().as_deref(), Some("m"));
        let named = Spec::parse(&format!("{text}group = 'custom'\n")).unwrap();
        let cells = named.cells().unwrap();
        assert_eq!(
            named.group_for(&cells[0]).unwrap().as_deref(),
            Some("custom")
        );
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
            let refused = Spec::parse(&text);
            assert!(
                matches!(refused, Err(SpecError::Invalid(_))),
                "{bad} should be refused"
            );
            // The words are what a person reads to fix the spec, so they are tested here.
            let message = refused.unwrap_err().to_string();
            assert!(message.contains("{{ or }}"), "{message}");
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

    const WORKFLOW: &str = r#"
spec = 1
measurement = "build"
command = ["make"]
timeout = "10m"
repeat = 3
setup = ["./setup.sh"]
prepare = ["./prepare.sh"]
cleanup = ["./cleanup.sh"]
order = "shuffled"
seed = 7
env = { CARGO_TERM_COLOR = "never" }
conditions_from = { kernel = ["uname", "-r"] }
digests = { runner = "target/release/runner" }

[[cell]]
name = "host"
command = ["./host.sh"]
env = { MODE = "host" }
prepare = ["./fresh.sh"]
conditions = { place = "host" }

[[cell]]
name = "guest"
"#;

    /// The same, for the workflow fields of ADR yufv.
    #[test]
    fn the_schema_and_the_parser_agree_on_the_workflow_fields() {
        let checked = agree_on_every_one_field_change(WORKFLOW);
        assert!(checked > 50, "only {checked} changes checked");
    }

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

    // ---- requests, predictions and specs without a command (ADR 23x5) ----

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

    // ---- concurrent copies (ADR dz8c) ----

    #[test]
    fn copies_are_read_and_recorded_as_a_condition_of_every_cell() {
        let spec = Spec::parse(&format!("{BASE}copies = 4\n")).expect("a valid spec");
        let cell = first_cell(&spec);
        assert!(spec.has_copies());
        assert_eq!(spec.copies_for(&cell).unwrap(), Some(4));
        assert_eq!(
            spec.conditions_for(&cell).get("copies").map(String::as_str),
            Some("4")
        );
        assert_eq!(spec.describe(&cell).unwrap()["copies"], json!(4));
        let plain = Spec::parse(BASE).unwrap();
        assert!(!plain.has_copies());
        assert_eq!(plain.copies_for(&first_cell(&plain)).unwrap(), None);
        assert!(!plain
            .conditions_for(&first_cell(&plain))
            .contains_key("copies"));
        assert_eq!(
            plain.describe(&first_cell(&plain)).unwrap()["copies"],
            Json::Null
        );
    }

    #[test]
    fn a_grid_parameter_named_copies_sets_the_copies_of_each_cell() {
        let spec = Spec::parse(&format!(
            "{BASE}group = \"n{{copies}}\"\n[grid]\ncopies = [1, 4]\n"
        ))
        .expect("a valid spec");
        assert!(spec.has_copies());
        let cells = spec.cells().unwrap();
        let copies: Vec<Option<u32>> = cells.iter().map(|c| spec.copies_for(c).unwrap()).collect();
        assert_eq!(copies, [Some(1), Some(4)]);
        assert_eq!(
            spec.conditions_for(&cells[1])
                .get("copies")
                .map(String::as_str),
            Some("4")
        );
        assert_eq!(spec.group_for(&cells[1]).unwrap().as_deref(), Some("n4"));
    }

    #[test]
    fn copies_outside_1_to_64_or_not_whole_are_refused() {
        for bad in ["0", "65", "-1", "1.5", "\"4\"", "true"] {
            let error = Spec::parse(&format!("{BASE}copies = {bad}\n")).unwrap_err();
            assert!(matches!(error, SpecError::Invalid(_)), "{bad}: {error}");
            let error = Spec::parse(&format!("{BASE}[grid]\ncopies = [2, {bad}]\n")).unwrap_err();
            assert!(
                matches!(error, SpecError::Invalid(_)),
                "grid {bad}: {error}"
            );
        }
        for good in ["1", "64"] {
            assert!(Spec::parse(&format!("{BASE}copies = {good}\n")).is_ok());
            assert!(Spec::parse(&format!("{BASE}[grid]\ncopies = [{good}]\n")).is_ok());
        }
    }

    #[test]
    fn copies_as_a_number_and_a_grid_parameter_at_once_are_refused() {
        let error =
            Spec::parse(&format!("{BASE}copies = 2\n[grid]\ncopies = [1, 4]\n")).unwrap_err();
        assert!(
            matches!(&error, SpecError::Invalid(detail) if detail.contains("set one")),
            "{error}"
        );
    }

    #[test]
    fn copies_refuse_a_service_a_request_and_a_prediction() {
        let others = [
            "http = { url = \"http://h.test/ready\" }\n".to_string(),
            "[service]\ncommand = [\"srv\"]\nready = \"http://h.test/health\"\nready_timeout = \"1m\"\n".to_string(),
            PREDICTION.replace("{model}", "x"),
        ];
        for other in &others {
            assert!(Spec::parse(&format!("{BASE}{other}")).is_ok(), "{other}");
            for copies in ["copies = 2\n", ""] {
                let grid = if copies.is_empty() {
                    "[grid]\ncopies = [2]\n"
                } else {
                    ""
                };
                let text = format!("{BASE}{copies}{other}{grid}");
                let error = Spec::parse(&text).unwrap_err();
                assert!(
                    matches!(&error, SpecError::Invalid(detail) if detail.contains("copies")),
                    "{text}: {error}"
                );
            }
        }
    }

    #[test]
    fn copies_is_not_also_a_condition() {
        let fixed = format!("{BASE}copies = 2\nconditions = {{ copies = \"8\" }}\n");
        assert!(matches!(Spec::parse(&fixed), Err(SpecError::Invalid(_))));
        let grid = format!("{BASE}conditions = {{ copies = \"8\" }}\n[grid]\ncopies = [2]\n");
        assert_eq!(
            Spec::parse(&grid),
            Err(SpecError::NameClash("copies".into()))
        );
        let without = format!("{BASE}conditions = {{ copies = \"8\" }}\n");
        assert!(Spec::parse(&without).is_ok(), "only a fact without copies");
    }

    // ---- observations read from a command's JSON (ADR dz8c) ----

    const OBSERVE: &str = "[[observe]]\nname = \"peak\"\npointer = \"/memory/peak\"\nunit = \"MiB\"\nbetter = \"lower\"\n\n[[observe]]\nname = \"rate\"\npointer = \"/rate\"\nunit = \"tok/s\"\nbetter = \"higher\"\n\n[[observe]]\nname = \"size\"\npointer = \"/size\"\nunit = \"bytes\"\n\n[[observe]]\nname = \"ok\"\npointer = \"/ok\"\nkind = \"flag\"\n\n[[observe]]\nname = \"engine\"\npointer = \"/engine/name\"\nkind = \"text\"\n";

    fn observed(extra: &str) -> Result<Spec, SpecError> {
        Spec::parse(&format!("{BASE}{extra}"))
    }

    #[test]
    fn observe_entries_read_their_kinds_units_and_directions() {
        let spec = observed(OBSERVE).expect("a valid spec");
        let kinds: Vec<(&str, &str, ObserveKind)> = spec
            .observe
            .iter()
            .map(|o| (o.name.as_str(), o.pointer.as_str(), o.kind.clone()))
            .collect();
        let number = |unit: &str, better| ObserveKind::Number {
            unit: unit.into(),
            better,
        };
        assert_eq!(
            kinds,
            [
                (
                    "peak",
                    "/memory/peak",
                    number("MiB", Direction::LowerIsBetter)
                ),
                ("rate", "/rate", number("tok/s", Direction::HigherIsBetter)),
                ("size", "/size", number("bytes", Direction::NoPreference)),
                ("ok", "/ok", ObserveKind::Flag),
                ("engine", "/engine/name", ObserveKind::Text),
            ]
        );
    }

    #[test]
    fn an_observe_entry_that_is_not_well_formed_is_refused() {
        let entry = "[[observe]]\nname = \"peak\"\npointer = \"/memory/peak\"\nunit = \"MiB\"\n";
        assert!(observed(entry).is_ok());
        for (from, to, says) in [
            ("name = \"peak\"", "name = \"a peak\"", "observe name"),
            ("\"/memory/peak\"", "\"memory/peak\"", "JSON Pointer"),
            ("\"/memory/peak\"", "\"/a~2\"", "JSON Pointer"),
            ("unit = \"MiB\"\n", "", "needs a unit"),
            ("unit = \"MiB\"", "unit = \" \"", "blank"),
            (
                "unit = \"MiB\"",
                "unit = \"MiB\"\nkind = \"flag\"",
                "flag or text",
            ),
            (
                "unit = \"MiB\"",
                "kind = \"text\"\nbetter = \"lower\"",
                "flag or text",
            ),
            (
                "unit = \"MiB\"",
                "kind = \"flag\"\nunit = \"x\"",
                "flag or text",
            ),
            (
                "unit = \"MiB\"",
                "unit = \"MiB\"\nbetter = \"up\"",
                "better",
            ),
            (
                "unit = \"MiB\"",
                "unit = \"MiB\"\nkind = \"predicted\"",
                "kind",
            ),
            (
                "unit = \"MiB\"",
                "unit = \"MiB\"\ncolour = \"red\"",
                "colour",
            ),
        ] {
            let text = entry.replace(from, to);
            assert_ne!(text, entry, "{from} is in the entry");
            let error = observed(&text).unwrap_err();
            assert!(
                matches!(&error, SpecError::Invalid(detail) if detail.contains(says)),
                "{to}: {error}"
            );
        }
        assert!(observed(&entry.replace("\"/memory/peak\"", "\"\"")).is_ok());
        assert!(observed(&entry.replace("\"/memory/peak\"", "\"/a~0b/c~1d\"")).is_ok());
        assert!(
            observed(&entry.replace("\"/memory/peak\"", "\"/{model}\"")).is_ok(),
            "a pointer is literal: a brace is a character of a key, not a placeholder"
        );
    }

    #[test]
    fn observe_names_are_unique_and_not_a_predictions_name() {
        let entry = "[[observe]]\nname = \"peak\"\npointer = \"/p\"\nunit = \"MiB\"\n";
        let twice = observed(&format!("{entry}{entry}")).unwrap_err();
        assert!(
            matches!(&twice, SpecError::Invalid(detail) if detail.contains("twice")),
            "{twice}"
        );
        let clash = format!(
            "{}{entry}",
            PREDICTION
                .replace("{model}", "x")
                .replace("estimate", "peak")
        );
        let error = observed(&clash).unwrap_err();
        assert!(
            matches!(&error, SpecError::Invalid(detail) if detail.contains("prediction")),
            "{error}"
        );
    }

    #[test]
    fn observe_needs_a_command() {
        let text = format!(
            "spec = 1\nmeasurement = \"m\"\ntimeout = \"5s\"\nrepeat = 1\n[[observe]]\nname = \"x\"\npointer = \"/x\"\nunit = \"ms\"\n{SERVICE}"
        );
        let error = Spec::parse(&text).unwrap_err();
        assert!(
            matches!(&error, SpecError::Invalid(detail) if detail.contains("no command")),
            "{error}"
        );
    }

    #[test]
    fn observations_are_read_from_any_json_by_their_pointers() {
        let spec = observed(OBSERVE).unwrap();
        let output =
            br#"{"memory": {"peak": 812.5}, "rate": 31, "size": 7, "ok": true, "engine": {"name": "llama"}, "other": [1]}"#;
        let observations = spec
            .read_observations(output)
            .expect("every pointer finds its value");
        let number = |name: &str, value, unit: &str, better| Observation {
            name: name.into(),
            value: Observed::Number {
                value,
                unit: unit.into(),
                better,
            },
        };
        assert_eq!(
            observations,
            [
                number("peak", 812.5, "MiB", Direction::LowerIsBetter),
                number("rate", 31.0, "tok/s", Direction::HigherIsBetter),
                number("size", 7.0, "bytes", Direction::NoPreference),
                Observation {
                    name: "ok".into(),
                    value: Observed::Flag(true)
                },
                Observation {
                    name: "engine".into(),
                    value: Observed::Text("llama".into())
                },
            ]
        );
    }

    #[test]
    fn an_equals_value_must_be_of_the_entrys_kind_and_is_checked_against_the_output() {
        let entry = |extra: &str| {
            observed(&format!(
                "[[observe]]\nname = \"status\"\npointer = \"/status\"\n{extra}\n"
            ))
        };
        let status = entry("unit = \"code\"\nequals = 0").expect("a number equals");
        assert_eq!(status.observe[0].equals, Some(json!(0)));
        assert!(entry("kind = \"flag\"\nequals = true").is_ok());
        assert!(entry("kind = \"text\"\nequals = \"ok\"").is_ok());
        for extra in [
            "unit = \"code\"\nequals = \"0\"",
            "unit = \"code\"\nequals = true",
            "kind = \"flag\"\nequals = 1",
            "kind = \"text\"\nequals = 1",
        ] {
            let error = entry(extra).unwrap_err();
            assert!(error.to_string().contains("equals must be"), "{error}");
        }

        // A run passes when the pointer finds the value its entry names, 0 and 0.0 alike.
        assert!(status.read_observations(br#"{"status": 0.0}"#).is_ok());
        let error = status.read_observations(br#"{"status": 1}"#).unwrap_err();
        assert_eq!(
            error,
            ObserveError::Mismatch(vec![Mismatch {
                name: "status".into(),
                pointer: "/status".into(),
                expected: json!(0),
                found: json!(1),
            }])
        );
        assert!(error
            .to_string()
            .contains("'/status' is 1 where observe 'status' must be 0"));

        // A value of another kind is still a pointer that found the wrong kind, not a mismatch.
        let error = status.read_observations(br#"{"status": "0"}"#).unwrap_err();
        assert!(matches!(error, ObserveError::Unread(_)), "{error:?}");
    }

    #[test]
    fn a_pointer_that_finds_nothing_or_another_kind_is_named_in_the_error() {
        let spec = observed(OBSERVE).unwrap();
        let output = br#"{"memory": {"peak": "812"}, "rate": 31, "size": null, "ok": 1, "engine": {"name": "llama"}}"#;
        let error = spec.read_observations(output).unwrap_err();
        let ObserveError::Unread(unread) = &error else {
            panic!("{error:?}")
        };
        let found: Vec<(&str, Option<JsonKind>)> = unread
            .iter()
            .map(|u| (u.pointer.as_str(), u.found))
            .collect();
        assert_eq!(
            found,
            [
                ("/memory/peak", Some(JsonKind::Text)),
                ("/size", Some(JsonKind::Null)),
                ("/ok", Some(JsonKind::Number)),
            ]
        );
        let renamed = br#"{"memory": {"peak_mib": 812}, "rate": 31, "size": 7, "ok": true, "engine": {"name": "x"}}"#;
        let error = spec.read_observations(renamed).unwrap_err();
        assert_eq!(
            error,
            ObserveError::Unread(vec![Unread {
                name: "peak".into(),
                pointer: "/memory/peak".into(),
                wanted: "number",
                found: None,
            }]),
            "a renamed field is a failure, never a gap"
        );
        assert!(
            error.to_string().contains("'/memory/peak' found nothing"),
            "{error}"
        );
        for not_json in [
            &b"took 8 ms"[..],
            b"",
            b"{\"a\": 1} trailing",
            &[0xff, 0xfe],
        ] {
            assert!(
                matches!(
                    spec.read_observations(not_json),
                    Err(ObserveError::NotJson(_))
                ),
                "{not_json:?}"
            );
        }
    }

    #[test]
    fn an_escaped_pointer_and_the_empty_pointer_read_what_they_name() {
        let spec = observed(
            "[[observe]]\nname = \"a\"\npointer = \"/a~1b/c~0d/1\"\nunit = \"ms\"\n[[observe]]\nname = \"all\"\npointer = \"\"\nkind = \"text\"\n",
        )
        .unwrap();
        let error = spec
            .read_observations(br#"{"a/b": {"c~d": [0, 5]}}"#)
            .unwrap_err();
        assert!(
            matches!(&error, ObserveError::Unread(u) if u.len() == 1 && u[0].name == "all"),
            "{error:?}"
        );
        let whole = Spec::parse(&format!(
            "{BASE}[[observe]]\nname = \"all\"\npointer = \"\"\nunit = \"ms\"\n"
        ))
        .unwrap();
        assert_eq!(
            whole.read_observations(b"42").unwrap()[0].value,
            Observed::Number {
                value: 42.0,
                unit: "ms".into(),
                better: Direction::NoPreference
            }
        );
        let nested =
            observed("[[observe]]\nname = \"a\"\npointer = \"/a~1b/c~0d/1\"\nunit = \"ms\"\n")
                .unwrap();
        assert_eq!(
            nested
                .read_observations(br#"{"a/b": {"c~d": [0, 5]}}"#)
                .unwrap()[0]
                .value,
            Observed::Number {
                value: 5.0,
                unit: "ms".into(),
                better: Direction::NoPreference
            }
        );
    }

    const WITH_COPIES_AND_OBSERVE: &str = r#"
spec = 1
measurement = "sandboxes"
command = ["./run-once", "--fixed"]
timeout = "10m"
repeat = 3
copies = 4
conditions = { image = "small" }

[[observe]]
name = "peak"
pointer = "/memory/peak"
unit = "MiB"
better = "lower"

[[observe]]
name = "ok"
pointer = "/ok"
kind = "flag"

[[observe]]
name = "engine"
pointer = "/engine"
kind = "text"
"#;

    const WITH_GRID_COPIES: &str = r#"
spec = 1
measurement = "sandboxes"
command = ["./run-once"]
timeout = "10m"
repeat = 3

[grid]
copies = [1, 4]
image = ["small"]
"#;

    /// The same agreement of schema and parser, for copies and observe entries.
    #[test]
    fn the_schema_and_the_parser_agree_on_copies_and_observe() {
        let checked = agree_on_every_one_field_change(WITH_COPIES_AND_OBSERVE);
        assert!(checked > 100, "only {checked} changes checked");
        let checked = agree_on_every_one_field_change(WITH_GRID_COPIES);
        assert!(checked > 50, "only {checked} changes checked");
        // Changes no one-field change of these bases makes: two fields at once.
        let validator = jsonschema::validator_for(&schema()).expect("a valid schema");
        for text in [
            format!("{BASE}copies = 2\n[grid]\ncopies = [1]\n"),
            format!("{BASE}copies = 2\nhttp = {{ url = \"http://h.test\" }}\n"),
            format!("{BASE}http = {{ url = \"http://h.test\" }}\n[grid]\ncopies = [1]\n"),
            format!("{BASE}copies = 2\nconditions = {{ copies = \"1\" }}\n"),
            format!("{BASE}copies = 2\n{}", PREDICTION.replace("{model}", "x")),
            format!(
                "spec = 1\nmeasurement = \"m\"\ntimeout = \"5s\"\nrepeat = 1\n[[observe]]\nname = \"x\"\npointer = \"/x\"\nunit = \"ms\"\n{SERVICE}"
            ),
        ] {
            let value = serde_json::to_value(toml::from_str::<toml::Table>(&text).unwrap()).unwrap();
            assert!(Spec::parse(&text).is_err(), "{text}");
            assert!(!validator.is_valid(&value), "the schema accepts {text}");
        }
    }

    // ---- a command whose output is not read (ADR dz8c) ----

    #[test]
    fn output_none_is_read_and_reads_no_output() {
        let spec = Spec::parse(&format!("{BASE}output = \"none\"\n")).expect("a valid spec");
        assert_eq!(spec.output, Output::None);
        assert!(!spec.reads_output());
        assert!(!spec.has_lines());
        assert_eq!(Output::None.name(), "none");
        assert!(Spec::parse(BASE).unwrap().reads_output());
    }

    #[test]
    fn output_none_is_refused_with_observe_by_the_parser_and_the_schema() {
        let validator = jsonschema::validator_for(&schema()).expect("a valid schema");
        let text = format!(
            "{BASE}output = \"none\"\n[[observe]]\nname = \"x\"\npointer = \"/x\"\nunit = \"ms\"\n"
        );
        assert!(
            matches!(Spec::parse(&text), Err(SpecError::Invalid(_))),
            "{text}"
        );
        let value = serde_json::to_value(toml::from_str::<toml::Table>(&text).unwrap()).unwrap();
        assert!(!validator.is_valid(&value), "the schema accepts {text}");
        let alone = format!("{BASE}output = \"none\"\n");
        let value = serde_json::to_value(toml::from_str::<toml::Table>(&alone).unwrap()).unwrap();
        assert!(validator.is_valid(&value), "the schema refuses {alone}");
    }

    // ---- many runs from one command (ADR dz8c) ----

    #[test]
    fn output_is_one_by_default_and_lines_when_the_spec_says_so() {
        let one = Spec::parse(BASE).expect("a valid spec");
        assert_eq!(one.output, Output::One);
        assert!(!one.has_lines());
        let lines = Spec::parse(&format!("{BASE}output = \"lines\"\n")).expect("a valid spec");
        assert_eq!(lines.output, Output::Lines);
        assert!(lines.has_lines());
        assert_eq!(Output::Lines.name(), "lines");
        assert_eq!(Output::One.name(), "one");
        let bad = Spec::parse(&format!("{BASE}output = \"many\"\n")).unwrap_err();
        assert!(matches!(bad, SpecError::Invalid(_)), "{bad}");
    }

    #[test]
    fn lines_are_refused_with_copies_a_run_service_http_or_a_prediction_naming_both() {
        for (other, named) in [
            ("copies = 2\n".to_string(), "copies"),
            ("[grid]\ncopies = [1, 2]\n".to_string(), "copies"),
            (
                format!("{}lifetime = \"run\"\n", SERVICE.replace("{model}", "x")),
                "[service]",
            ),
            ("http = { url = \"http://h.test\" }\n".to_string(), "http"),
            (PREDICTION.replace("{model}", "x"), "[[prediction]]"),
        ] {
            let text = format!("{BASE}output = \"lines\"\n{other}");
            let error = Spec::parse(&text).unwrap_err();
            assert!(
                matches!(&error, SpecError::Invalid(detail) if detail.contains("output = \"lines\"") && detail.contains(named)),
                "{text}: {error}"
            );
            let one = format!("{BASE}output = \"one\"\n{other}");
            assert!(Spec::parse(&one).is_ok(), "{one}");
        }
    }

    #[test]
    fn lines_are_read_with_a_service_of_lifetime_cell_and_refused_with_run() {
        // One cell's service serves all of its lines, so the lines are the cell's runs.
        let cell = format!(
            "{BASE}output = \"lines\"\n{}",
            SERVICE.replace("{model}", "x")
        );
        let parsed = Spec::parse(&cell).unwrap_or_else(|e| panic!("{cell}: {e}"));
        assert!(parsed.has_lines());
        assert!(parsed.service.is_some());
        let run = format!("{cell}lifetime = \"run\"\n");
        let error = Spec::parse(&run).unwrap_err();
        assert!(
            matches!(&error, SpecError::Invalid(detail) if detail.contains("lifetime run")),
            "{run}: {error}"
        );
    }

    const WITH_LINES: &str = r#"
spec = 1
measurement = "cases"
command = ["./run-cases"]
timeout = "1h"
repeat = 3
warmup = 1
output = "lines"

[[observe]]
name = "ok"
pointer = "/ok"
kind = "flag"

[grid]
model = ["small", "large"]
"#;

    /// The schema and the parser agree on `output`, alone and with what it may not go with.
    #[test]
    fn the_schema_and_the_parser_agree_on_output() {
        let checked = agree_on_every_one_field_change(WITH_LINES);
        assert!(checked > 50, "only {checked} changes checked");
        let validator = jsonschema::validator_for(&schema()).expect("a valid schema");
        for text in [
            format!("{BASE}output = \"lines\"\ncopies = 2\n"),
            format!("{BASE}output = \"lines\"\n[grid]\ncopies = [1]\n"),
            format!("{BASE}output = \"lines\"\nhttp = {{ url = \"http://h.test\" }}\n"),
            format!(
                "{BASE}output = \"lines\"\n{}lifetime = \"run\"\n",
                SERVICE.replace("{model}", "x")
            ),
            format!(
                "{BASE}output = \"lines\"\n{}",
                PREDICTION.replace("{model}", "x")
            ),
        ] {
            let value =
                serde_json::to_value(toml::from_str::<toml::Table>(&text).unwrap()).unwrap();
            assert!(Spec::parse(&text).is_err(), "{text}");
            assert!(!validator.is_valid(&value), "the schema accepts {text}");
        }
        // A service of lifetime cell serves the cell's lines, so the schema and the parser take it.
        let text = format!(
            "{BASE}output = \"lines\"\n{}lifetime = \"cell\"\n",
            SERVICE.replace("{model}", "x")
        );
        let value = serde_json::to_value(toml::from_str::<toml::Table>(&text).unwrap()).unwrap();
        assert!(Spec::parse(&text).is_ok(), "{text}");
        assert!(validator.is_valid(&value), "the schema refuses {text}");
    }

    // ---- the workflow of ADR yufv ----

    #[test]
    fn cells_are_a_parameter_with_their_own_command_env_prepare_and_conditions() {
        let spec = Spec::parse(WORKFLOW).expect("a valid spec");
        let cells = spec.cells().unwrap();
        assert_eq!(cells.len(), 2);
        let host = &cells[0];
        assert_eq!(spec.group_for(host).unwrap().as_deref(), Some("host"));
        assert_eq!(spec.command_for(host).unwrap().unwrap(), ["./host.sh"]);
        assert_eq!(spec.prepare_for(host).unwrap().unwrap(), ["./fresh.sh"]);
        assert_eq!(
            spec.env_for(host).unwrap(),
            [
                ("CARGO_TERM_COLOR".to_string(), "never".to_string()),
                ("MODE".to_string(), "host".to_string())
            ]
        );
        assert_eq!(
            spec.conditions_for(host).get("place").map(String::as_str),
            Some("host")
        );
        assert_eq!(
            spec.conditions_for(host).get("cell").map(String::as_str),
            Some("host")
        );
        let guest = &cells[1];
        assert_eq!(
            spec.command_for(guest).unwrap().unwrap(),
            ["make"],
            "the spec's command"
        );
        assert_eq!(spec.prepare_for(guest).unwrap().unwrap(), ["./prepare.sh"]);
        assert_eq!(spec.cleanup_for(guest).unwrap().unwrap(), ["./cleanup.sh"]);
        assert_eq!(spec.setup().unwrap(), ["./setup.sh"]);
        assert_eq!(spec.order, SpecOrder::Shuffled { seed: Some(7) });
        assert_eq!(
            spec.conditions_from,
            [(
                "kernel".to_string(),
                vec!["uname".to_string(), "-r".to_string()]
            )]
        );
        assert_eq!(
            spec.digests,
            [("runner".to_string(), "target/release/runner".to_string())]
        );
    }

    #[test]
    fn cells_cross_a_grid_and_fill_placeholders_in_env_and_steps() {
        let text = format!(
            "{BASE}prepare = [\"cp\", \"{{cell}}\", \"{{size}}\"]\nenv = {{ SIZE = \"{{size}}\" }}\n[[cell]]\nname = \"a\"\n[[cell]]\nname = \"b\"\n[grid]\nsize = [1, 2]\n"
        );
        let spec = Spec::parse(&text).expect("a valid spec");
        let cells = spec.cells().unwrap();
        assert_eq!(cells.len(), 4);
        assert_eq!(
            spec.prepare_for(&cells[3]).unwrap().unwrap(),
            ["cp", "b", "2"]
        );
        assert_eq!(
            spec.env_for(&cells[3]).unwrap(),
            [("SIZE".to_string(), "2".to_string())]
        );
    }

    #[test]
    fn a_spec_without_a_command_needs_one_in_every_cell() {
        let without = "spec = 1\nmeasurement = \"m\"\ntimeout = \"5s\"\nrepeat = 1\n";
        let all = format!("{without}[[cell]]\nname = \"a\"\ncommand = [\"x\"]\n[[cell]]\nname = \"b\"\ncommand = [\"y\"]\n");
        assert!(Spec::parse(&all).expect("valid").has_command());
        let one =
            format!("{without}[[cell]]\nname = \"a\"\ncommand = [\"x\"]\n[[cell]]\nname = \"b\"\n");
        assert!(Spec::parse(&one).is_err());
    }

    #[test]
    fn the_runners_conditions_and_clashes_are_refused() {
        for bad in [
            "conditions = { batch = \"x\" }\n",
            "conditions = { order = \"x\" }\n",
            "[grid]\norder_seed = [1]\n",
            "conditions_from = { batch = [\"x\"] }\n",
        ] {
            assert!(Spec::parse(&format!("{BASE}{bad}")).is_err(), "{bad}");
        }
        let two = format!("{BASE}[[cell]]\nname = \"a\"\n[[cell]]\nname = \"a\"\n");
        assert!(Spec::parse(&two).is_err(), "two cells of one name");
        let grid_cell = format!("{BASE}[[cell]]\nname = \"a\"\n[grid]\ncell = [\"b\"]\n");
        assert!(Spec::parse(&grid_cell).is_err());
        let clash = format!(
            "{BASE}digests = {{ runner = \"f\" }}\nconditions = {{ runner_sha256 = \"x\" }}\n"
        );
        assert_eq!(
            Spec::parse(&clash),
            Err(SpecError::NameClash("runner_sha256".into()))
        );
    }

    #[test]
    fn setup_and_conditions_from_have_no_placeholders_and_seed_needs_shuffled() {
        assert!(Spec::parse(&format!(
            "{BASE}setup = [\"x\", \"{{m}}\"]\n[grid]\nm = [1]\n"
        ))
        .is_err());
        assert!(Spec::parse(&format!(
            "{BASE}conditions_from = {{ k = [\"{{m}}\"] }}\n[grid]\nm = [1]\n"
        ))
        .is_err());
        assert!(Spec::parse(&format!("{BASE}seed = 3\n")).is_err());
        assert!(Spec::parse(&format!("{BASE}order = \"interleaved\"\nseed = 3\n")).is_err());
        let shuffled = Spec::parse(&format!("{BASE}order = \"shuffled\"\n")).unwrap();
        assert_eq!(shuffled.order, SpecOrder::Shuffled { seed: None });
        assert_eq!(Spec::parse(BASE).unwrap().order, SpecOrder::Cells);
    }

    #[test]
    fn a_cell_service_needs_the_cells_order() {
        let service =
            "[service]\ncommand = [\"./s\"]\nready = \"http://h.test/\"\nready_timeout = \"5s\"\n";
        assert!(Spec::parse(&format!("{BASE}order = \"interleaved\"\n{service}")).is_err());
        assert!(Spec::parse(&format!(
            "{BASE}order = \"interleaved\"\n{service}lifetime = \"run\"\n"
        ))
        .is_ok());
    }

    const TWO_CELLS: &str = r#"
spec = 1
measurement = "build"
command = ["make"]
timeout = "10m"
repeat = 1
warmup = 0

[[cell]]
name = "host"
command = ["./host.sh"]

[[cell]]
name = "guest"
command = ["./guest.sh"]
"#;

    fn positions(cells: &[(usize, Cell)]) -> Vec<usize> {
        cells.iter().map(|(position, _)| *position).collect()
    }

    #[test]
    fn one_named_cell_is_chosen_and_keeps_its_grid_position() {
        let spec = Spec::parse(TWO_CELLS).unwrap();
        let chosen = spec.cells_named(&["guest".to_string()]).unwrap();
        assert_eq!(positions(&chosen), [2]);
        assert_eq!(
            spec.command_for(&chosen[0].1).unwrap().unwrap(),
            ["./guest.sh"]
        );
    }

    #[test]
    fn two_named_cells_are_chosen_in_grid_order() {
        let spec = Spec::parse(TWO_CELLS).unwrap();
        let both = ["guest".to_string(), "host".to_string()];
        assert_eq!(positions(&spec.cells_named(&both).unwrap()), [1, 2]);
    }

    #[test]
    fn a_grid_cell_is_named_by_its_group_and_keeps_its_position() {
        let spec = Spec::parse(SPEC).unwrap();
        let cells = spec.cells().unwrap();
        let group = spec.group_for(&cells[2]).unwrap().unwrap();
        let chosen = spec.cells_named(std::slice::from_ref(&group)).unwrap();
        assert_eq!(positions(&chosen), [3]);
        assert_eq!(spec.group_for(&chosen[0].1).unwrap().unwrap(), group);
    }

    #[test]
    fn no_name_chooses_every_cell() {
        let spec = Spec::parse(SPEC).unwrap();
        assert_eq!(positions(&spec.cells_named(&[]).unwrap()), [1, 2, 3, 4]);
    }

    #[test]
    fn a_name_no_cell_has_is_refused_with_the_names_there_are() {
        let spec = Spec::parse(TWO_CELLS).unwrap();
        let error = spec
            .cells_named(&["host".to_string(), "nope".to_string()])
            .unwrap_err();
        match error {
            SpecError::NoSuchCell(name, known) => {
                assert_eq!(name, "nope");
                assert_eq!(known, ["guest", "host"]);
            }
            other => panic!("expected NoSuchCell, got {other:?}"),
        }
    }

    #[test]
    fn an_env_name_is_a_variable_name() {
        for bad in ["\"1A\"", "\"A-B\"", "\"\""] {
            assert!(
                Spec::parse(&format!("{BASE}env = {{ {bad} = \"x\" }}\n")).is_err(),
                "{bad}"
            );
        }
    }

    #[test]
    fn setup_env_returns_only_fixed_entries() {
        let spec = Spec::parse(&format!(
            "{BASE}setup = [\"./init.sh\"]\n[env]\nFIXED = \"yes\"\nESCAPED = \"{{{{lit}}}}\"\nPER_CELL = \"{{model}}\"\n[grid]\nmodel = [\"a\"]\n"
        ))
        .unwrap();
        assert_eq!(
            spec.setup_env(),
            vec![
                ("ESCAPED".to_string(), "{lit}".to_string()),
                ("FIXED".to_string(), "yes".to_string()),
            ]
        );
    }

    #[test]
    fn conditions_from_unescapes_doubled_braces() {
        let spec = Spec::parse(&format!(
            "{BASE}[conditions_from]\nfmt = [\"git\", \"log\", \"-1\", \"--format={{{{H}}}}\"]\n"
        ))
        .unwrap();
        assert_eq!(
            &spec
                .conditions_from
                .iter()
                .find(|(k, _)| k == "fmt")
                .unwrap()
                .1,
            &vec![
                "git".to_string(),
                "log".to_string(),
                "-1".to_string(),
                "--format={H}".to_string(),
            ]
        );
    }

    #[test]
    fn remaining_condition_name_clashes_are_refused() {
        for bad in [
            format!("{BASE}[digests]\nspec = \"file.bin\"\n"),
            format!("{BASE}[conditions]\nspec_sha256 = \"abc\"\n"),
            format!("{BASE}[conditions]\nspec_version = \"1\"\n"),
            format!("{BASE}[conditions_from]\nspec_sha256 = [\"echo\", \"x\"]\n"),
            "spec = 1\nmeasurement = \"m\"\ntimeout = \"5s\"\nrepeat = 1\n[digests]\nbin = \"a\"\n[[cell]]\nname = \"a\"\ncommand = [\"./a\"]\nconditions = { bin_sha256 = \"x\" }\n".to_string(),
            "spec = 1\nmeasurement = \"m\"\ntimeout = \"5s\"\nrepeat = 1\n[conditions_from]\nrev = [\"echo\", \"1\"]\n[[cell]]\nname = \"a\"\ncommand = [\"./a\"]\nconditions = { rev = \"x\" }\n".to_string(),
            "spec = 1\nmeasurement = \"m\"\ntimeout = \"5s\"\nrepeat = 1\ncopies = 2\n[[cell]]\nname = \"a\"\ncommand = [\"./a\"]\nconditions = { copies = \"2\" }\n".to_string(),
            "spec = 1\nmeasurement = \"m\"\ntimeout = \"5s\"\nrepeat = 1\n[[cell]]\nname = \"a\"\ncommand = [\"./a\"]\nconditions = { spec_sha256 = \"x\" }\n".to_string(),
        ] {
            assert!(Spec::parse(&bad).is_err(), "expected error for:\n{bad}");
        }
    }

    #[test]
    fn has_command_detects_command_in_any_cell() {
        let svc = "[service]\ncommand = [\"./srv\"]\nready = \"http://127.0.0.1/health\"\nready_timeout = \"5s\"\n";
        let mixed = Spec::parse(&format!(
            "spec = 1\nmeasurement = \"m\"\ntimeout = \"5s\"\nrepeat = 1\n{svc}[[cell]]\nname = \"no_cmd\"\n[[cell]]\nname = \"with_cmd\"\ncommand = [\"./run\"]\n"
        ))
        .unwrap();
        assert!(mixed.has_command());

        let none = Spec::parse(&format!(
            "spec = 1\nmeasurement = \"m\"\ntimeout = \"5s\"\nrepeat = 1\n{svc}[[cell]]\nname = \"a\"\n[[cell]]\nname = \"b\"\n"
        ))
        .unwrap();
        assert!(!none.has_command());
    }

    #[test]
    fn sha256_reader_matches_sha256_hex_across_multiple_chunks() {
        let data: Vec<u8> = (0..(150 * 1024)).map(|i| (i % 251) as u8).collect();
        let mut cursor = std::io::Cursor::new(&data);
        assert_eq!(sha256_reader(&mut cursor).unwrap(), sha256_hex(&data));
    }
}
