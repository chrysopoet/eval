//! Errors. Each case has its own variant, so callers decide on the variant, never on the text.

use std::fmt;

use crate::domain::RunId;

/// A run that breaks a rule of the format. Nothing is stored.
#[derive(Debug, Clone, PartialEq)]
pub enum ValidationError {
    InvalidName(String),
    NoObservations,
    DuplicateObservation(String),
    NonFiniteNumber(String),
    MissingUnit(String),
}

impl fmt::Display for ValidationError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidName(name) => write!(f, "'{name}' is not a valid name (letters, digits, '_', '-', '.'; up to 128 characters)"),
            Self::NoObservations => write!(f, "a run needs at least one observation"),
            Self::DuplicateObservation(name) => write!(f, "observation '{name}' appears twice in one run"),
            Self::NonFiniteNumber(name) => write!(f, "observation '{name}' has a value that is not a finite number"),
            Self::MissingUnit(name) => write!(f, "observation '{name}' needs a unit"),
        }
    }
}

impl std::error::Error for ValidationError {}

/// A store that could not do what was asked.
#[derive(Debug, Clone, PartialEq)]
pub enum StoreError {
    NotFound(RunId),
    /// The store could not be reached or written. The detail is for people.
    Unreachable(String),
    /// The store holds data this version cannot read. The detail is for people.
    CorruptData(String),
    /// The store was written by a newer version of ledgerbook.
    UnsupportedSchema {
        found: i64,
        supported: i64,
    },
}

impl fmt::Display for StoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotFound(id) => write!(f, "no run with id {}", id.0),
            Self::Unreachable(detail) => write!(f, "the store could not be used: {detail}"),
            Self::CorruptData(detail) => write!(f, "the store holds data this version cannot read: {detail}"),
            Self::UnsupportedSchema { found, supported } => write!(
                f,
                "the store was written by a newer version (schema {found}); this version reads schema {supported}"
            ),
        }
    }
}

impl std::error::Error for StoreError {}

/// Recording a run failed: either the run is invalid or the store refused it.
#[derive(Debug, Clone, PartialEq)]
pub enum RecordError {
    Invalid(ValidationError),
    Store(StoreError),
}

impl fmt::Display for RecordError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Invalid(error) => write!(f, "invalid run: {error}"),
            Self::Store(error) => write!(f, "{error}"),
        }
    }
}

impl std::error::Error for RecordError {}

impl From<ValidationError> for RecordError {
    fn from(error: ValidationError) -> Self {
        Self::Invalid(error)
    }
}

impl From<StoreError> for RecordError {
    fn from(error: StoreError) -> Self {
        Self::Store(error)
    }
}

/// Summarising failed because the runs do not agree on what an observation is.
#[derive(Debug, Clone, PartialEq)]
pub enum SummaryError {
    MixedKinds(String),
    MixedUnits(String),
}

impl fmt::Display for SummaryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MixedKinds(name) => write!(
                f,
                "observation '{name}' has numbers and flags in the same group"
            ),
            Self::MixedUnits(name) => write!(
                f,
                "observation '{name}' has different units or directions in the same group"
            ),
        }
    }
}

impl std::error::Error for SummaryError {}
