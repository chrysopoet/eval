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

mod grid;
mod observe;
mod raw;
pub mod replay;
mod schema;
mod template;
mod validate;

use std::fmt;
use std::time::Duration;

use ledgerbook::domain::Conditions;
use serde::Deserialize;
use sha2::{Digest, Sha256};

pub use observe::{JsonKind, Mismatch, ObserveError, ObserveKind, ObserveSpec, Unread};
pub use schema::schema;
pub use template::{parse_timeout, Template};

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

/// The content type of a body when the spec names none.
pub const DEFAULT_CONTENT_TYPE: &str = "application/json";

/// The prefix of the condition that records a predictor's command.
pub(crate) const PREDICTION_CONDITION: &str = "prediction.";

/// The suffix appended to a `[digests]` entry name to form its condition key.
pub(crate) const DIGEST_SUFFIX: &str = "_sha256";

/// Closed enum vocabularies shared between parser types and [`schema`].
pub(crate) const OUTPUT_NAMES: &[&str] = &["one", "lines", "none"];
pub(crate) const LIFETIME_NAMES: &[&str] = &["cell", "run"];
pub(crate) const METHOD_NAMES: &[&str] = &["GET", "POST"];
pub(crate) const ORDER_NAMES: &[&str] = &["cells", "interleaved", "shuffled"];
pub(crate) const OBSERVE_KIND_NAMES: &[&str] = &["number", "flag", "text"];
pub(crate) const BETTER_NAMES: &[&str] = &["lower", "higher", "none"];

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
    pub(crate) command: Option<Vec<Template>>,
    pub(crate) env: Vec<(String, Template)>,
    pub(crate) prepare: Option<Vec<Template>>,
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

/// One combination of grid values. Parameters are in name order.
#[derive(Debug, Clone, PartialEq)]
pub struct Cell {
    /// The values of the cell, one for each parameter, in name order.
    pub params: Vec<(String, Value)>,
}

impl Cell {
    pub(crate) fn value(&self, name: &str) -> Result<&Value, SpecError> {
        self.params
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value)
            .ok_or_else(|| SpecError::Placeholder {
                name: name.to_string(),
                field: None,
                known: self.params.iter().map(|(key, _)| key.clone()).collect(),
            })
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
    pub(crate) command: Vec<Template>,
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

/// The request the runner sends after each command that passes, or, in a spec without a command,
/// once the service is ready (ADR 23x5).
#[derive(Debug, Clone, PartialEq)]
pub struct HttpSpec {
    /// An `http://` or `https://` URL. It is literal: it has no placeholders.
    pub url: String,
    /// The method.
    pub method: Method,
    pub(crate) body: Option<BodyTemplate>,
    pub(crate) content_type: String,
}

/// The body as the spec writes it: `body` or `body_file`, each with placeholders.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum BodyTemplate {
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
    pub(crate) command: Vec<Template>,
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

/// Where a spec sets its copies (ADR dz8c).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Copies {
    /// `copies = N`: every cell runs N copies.
    Fixed(u32),
    /// A grid parameter named `copies`: each cell runs as many copies as its value.
    Grid,
}

/// A parsed, checked spec.
#[derive(Debug, Clone, PartialEq)]
pub struct Spec {
    /// What is measured: a name.
    pub measurement: String,
    pub(crate) command: Option<Vec<Template>>,
    /// The time limit of each run.
    pub timeout: Duration,
    /// The number of recorded runs of each cell.
    pub repeat: u32,
    /// The number of runs of each cell that are not recorded.
    pub warmup: u32,
    pub(crate) group: Option<Template>,
    /// The request the runner sends after each passing command (ADR 23x5).
    pub http: Option<HttpSpec>,
    /// The service to run while the command is measured, if any.
    pub service: Option<ServiceSpec>,
    /// The predictors, in the order the spec gives them.
    pub predictions: Vec<PredictionSpec>,
    pub(crate) copies: Option<Copies>,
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
    pub(crate) setup: Option<Vec<Template>>,
    pub(crate) prepare: Option<Vec<Template>>,
    pub(crate) cleanup: Option<Vec<Template>>,
    pub(crate) env: Vec<(String, Template)>,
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

impl Spec {
    /// Parses and checks a spec from its text.
    pub fn parse(text: &str) -> Result<Spec, SpecError> {
        validate::parse_spec(text)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
/// Why a spec was refused.
pub enum SpecError {
    /// The spec is not valid. The detail names the field or the line.
    Invalid(String),
    /// A placeholder names no grid parameter.
    Placeholder {
        /// The unknown placeholder name.
        name: String,
        /// The spec field where the placeholder appeared, if known.
        field: Option<String>,
        /// The grid parameter names defined by the spec, sorted.
        known: Vec<String>,
    },
    /// The grid has more cells than [`MAX_CELLS`].
    TooLarge(usize),
    /// Two sections of the spec define the same condition name.
    NameClash(String),
    /// No cell has this name: the name, and the names that cells have, sorted.
    NoSuchCell(String, Vec<String>),
}

impl fmt::Display for SpecError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Invalid(detail) => write!(f, "the spec is not valid: {detail}"),
            Self::Placeholder { name, field, known } => {
                let location = field
                    .as_deref()
                    .map(|path| format!("{path}: "))
                    .unwrap_or_default();
                let valid = if known.is_empty() {
                    "none".to_string()
                } else {
                    known.join(", ")
                };
                write!(
                    f,
                    "{location}'{{{name}}}' names no grid parameter of the spec (valid parameters: {valid})"
                )
            }
            Self::TooLarge(cells) => {
                write!(f, "the grid has {cells} cells; the limit is {MAX_CELLS}")
            }
            Self::NameClash(name) => {
                write!(
                    f,
                    "'{name}' is defined as a condition by more than one section of the spec"
                )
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
