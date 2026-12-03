//! CLI errors. Each has an exit code: 2 for a mistake in what the user asked, 1 for the environment.

use std::fmt;
use std::io;

use ledgerbook::error::{RecordError, StoreError, SummaryError};
use ledgerbook_json::JsonError;

use crate::location::LocationError;

#[derive(Debug)]
pub enum CliError {
    Usage(String),
    Io(io::Error),
    DataDir(io::Error),
    Location(LocationError),
    Clock,
    Json(JsonError),
    Store(StoreError),
    Record(RecordError),
    Summary(SummaryError),
    NoSuchGroup(String),
    NotNumeric(String),
}

impl CliError {
    pub fn exit_code(&self) -> u8 {
        match self {
            Self::Usage(_)
            | Self::Json(_)
            | Self::Summary(_)
            | Self::NoSuchGroup(_)
            | Self::NotNumeric(_)
            | Self::Record(RecordError::Invalid(_))
            | Self::Store(StoreError::NotFound(_)) => 2,
            Self::Io(_)
            | Self::DataDir(_)
            | Self::Location(_)
            | Self::Clock
            | Self::Store(_)
            | Self::Record(RecordError::Store(_)) => 1,
        }
    }
}

impl fmt::Display for CliError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Usage(detail) => write!(f, "{detail}"),
            Self::Io(error) => write!(f, "could not read input: {error}"),
            Self::DataDir(error) => write!(f, "could not create the data directory: {error}"),
            Self::Location(error) => write!(f, "{error}"),
            Self::Clock => write!(f, "the system clock is set before 1970"),
            Self::Json(error) => write!(f, "{error}"),
            Self::Store(error) => write!(f, "{error}"),
            Self::Record(error) => write!(f, "{error}"),
            Self::Summary(error) => write!(f, "{error}"),
            Self::NoSuchGroup(name) => write!(f, "no group named '{name}' has that observation"),
            Self::NotNumeric(name) => {
                write!(f, "group '{name}' has no numbers for that observation")
            }
        }
    }
}

impl From<io::Error> for CliError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

impl From<LocationError> for CliError {
    fn from(error: LocationError) -> Self {
        Self::Location(error)
    }
}

impl From<JsonError> for CliError {
    fn from(error: JsonError) -> Self {
        Self::Json(error)
    }
}

impl From<StoreError> for CliError {
    fn from(error: StoreError) -> Self {
        Self::Store(error)
    }
}

impl From<RecordError> for CliError {
    fn from(error: RecordError) -> Self {
        Self::Record(error)
    }
}

impl From<SummaryError> for CliError {
    fn from(error: SummaryError) -> Self {
        Self::Summary(error)
    }
}
