//! Errors. Each case has its own variant, so callers decide on the variant, never on the text.

use std::fmt;

use crate::domain::RunId;

/// A run that breaks a rule of the format. Nothing is stored.
#[derive(Debug, Clone, PartialEq)]
pub enum ValidationError {
    /// A name that is not 1 to 128 characters of letters, digits, `_`, `-` and `.`. Holds the name.
    InvalidName(String),
    /// A named field in a run holds an invalid name.
    InvalidFieldName {
        /// Which field held the invalid name (`measurement`, `group`, `condition`, or `observation`).
        field: &'static str,
        /// The invalid name as given.
        name: String,
    },
    /// The run has no observation.
    NoObservations,
    /// Two observations of the run have this name.
    DuplicateObservation(String),
    /// This observation holds a number that is not finite.
    NonFiniteNumber(String),
    /// This observation has a unit that is blank.
    MissingUnit(String),
}

impl fmt::Display for ValidationError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidName(name) => write!(
                f,
                "'{name}' is not a valid name (letters, digits, '_', '-', '.'; up to 128 characters)"
            ),
            Self::InvalidFieldName { field, name } => write!(
                f,
                "{field} '{name}' is not a valid name (letters, digits, '_', '-', '.'; up to 128 characters)"
            ),
            Self::NoObservations => write!(f, "a run needs at least one observation"),
            Self::DuplicateObservation(name) => {
                write!(f, "observation '{name}' appears twice in one run")
            }
            Self::NonFiniteNumber(name) => write!(
                f,
                "observation '{name}' has a value that is not a finite number"
            ),
            Self::MissingUnit(name) => write!(f, "observation '{name}' needs a unit"),
        }
    }
}

impl std::error::Error for ValidationError {}

/// A store that could not do what was asked.
#[derive(Debug, Clone, PartialEq)]
pub enum StoreError {
    /// There is no run with this id.
    NotFound(RunId),
    /// The store could not be reached or written. The detail is for people.
    Unreachable(String),
    /// The store holds data this version cannot read. The detail is for people.
    CorruptData(String),
    /// The store schema cannot be used in the requested access mode.
    UnsupportedSchema {
        /// The schema version of the file.
        found: i64,
        /// The newest schema version this build reads.
        supported: i64,
    },
    /// The tag name breaks the naming rules.
    InvalidTag(String),
    /// A query exceeded an explicit row or memory guardrail.
    LimitExceeded {
        /// Which guardrail was exceeded (`scanned_rows`, `matched_rows`, or `memory_bytes`).
        kind: &'static str,
        /// The configured bound.
        limit: usize,
        /// The observed count or approximate byte footprint when stopped.
        observed: usize,
        /// Actionable guidance for narrowing the query or raising the bound.
        hint: String,
    },
}

impl fmt::Display for StoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotFound(id) => write!(f, "no run with id {}", id.0),
            Self::Unreachable(detail) => write!(f, "the store could not be used: {detail}"),
            Self::CorruptData(detail) => write!(f, "the store holds data this version cannot read: {detail}"),
            Self::UnsupportedSchema { found, supported } if found < supported => write!(
                f,
                "store schema {found} is uninitialized or needs migration to schema {supported}. Inspection makes no changes; run `ledgerbook migrate --dry-run` to preview and `ledgerbook migrate` to upgrade"
            ),
            Self::UnsupportedSchema { found, supported } => write!(
                f,
                "the store was written by a newer version (schema {found}); this version reads schema {supported}"
            ),
            Self::InvalidTag(tag) => write!(
                f,
                "'{tag}' is not a valid name (letters, digits, '_', '-', '.'; up to 128 characters)"
            ),
            Self::LimitExceeded {
                kind,
                limit,
                observed,
                hint,
            } => write!(
                f,
                "query exceeded {kind} limit ({observed} > {limit}): {hint}"
            ),
        }
    }
}

impl std::error::Error for StoreError {}

/// Recording a run failed: either the run is invalid or the store refused it.
#[derive(Debug, Clone, PartialEq)]
pub enum RecordError {
    /// The run broke a rule, so it was not stored.
    Invalid(ValidationError),
    /// The store failed.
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
    /// A group holds figures of two kinds of this observation, such as numbers and flags, or two
    /// groups to compare hold different kinds.
    MixedKinds {
        /// The observation name.
        observation: String,
        /// Which group(s) and kinds disagreed.
        detail: String,
    },
    /// A group holds numbers of this observation with different units or directions.
    MixedUnits {
        /// The observation name.
        observation: String,
        /// Which group(s) and units or directions disagreed.
        detail: String,
    },
    /// The groups are so far apart that the difference of their medians is not a number.
    OutOfRange(String),
    /// A prediction of 0 in this observation: its relative error is not a number.
    ZeroPrediction(String),
    /// A group to compare has no figures of this observation at all: every run was left out, or
    /// none carries it. Not a mix of kinds.
    NoFigures(String),
    /// The observation is not numeric (text, flags, or predictions) where numeric figures are
    /// required (ADR dz8c, ADR 2etn).
    NotNumeric {
        /// The observation name.
        observation: String,
        /// The kind found (`text`, `flags`, or `predictions`).
        found: String,
        /// The group where the non-numeric observation was found, when tied to one group.
        group: Option<String>,
    },
    /// A tolerance in percent of a median was asked for an observation of flags, which have no
    /// median (ADR 2etn).
    NoTolerance(String),
    /// A bound on a memory observation was given without a unit, so its unit would be a guess
    /// (ADR 2etn).
    UnitRequired {
        /// The observation name.
        observation: String,
        /// The memory unit of the observation.
        unit: String,
    },
    /// A bound's unit does not convert to the observation's unit (ADR 2etn).
    UnitMismatch {
        /// The observation name.
        observation: String,
        /// The unit written on the bound.
        bound_unit: String,
        /// The unit of the observation.
        observation_unit: String,
    },
}

impl fmt::Display for SummaryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MixedKinds {
                observation,
                detail,
            } => write!(
                f,
                "observation '{observation}' has figures of different kinds ({detail})"
            ),
            Self::MixedUnits {
                observation,
                detail,
            } => write!(
                f,
                "observation '{observation}' has different units or directions ({detail})"
            ),
            Self::NoFigures(name) => write!(
                f,
                "observation '{name}' has no figures in one of the groups to compare"
            ),
            Self::NotNumeric {
                observation,
                found,
                group: Some(group),
            } => write!(
                f,
                "observation '{observation}' in group '{group}' is {found}, which is not numeric"
            ),
            Self::NotNumeric {
                observation,
                found,
                group: None,
            } => write!(
                f,
                "observation '{observation}' is {found}, which cannot be compared"
            ),
            Self::NoTolerance(name) => write!(
                f,
                "observation '{name}' is flags, which have no median for a tolerance"
            ),
            Self::UnitRequired { observation, unit } => write!(
                f,
                "a bound on '{observation}' (unit '{unit}', a memory size) needs a unit, such as 512MiB"
            ),
            Self::UnitMismatch {
                observation,
                bound_unit,
                observation_unit,
            } => write!(
                f,
                "bound unit '{bound_unit}' on '{observation}' does not convert to the observation's unit '{observation_unit}'"
            ),
            Self::ZeroPrediction(name) => write!(
                f,
                "observation '{name}' has a prediction of 0, which has no relative error"
            ),
            Self::OutOfRange(name) => write!(
                f,
                "observation '{name}': the groups are so far apart that the difference is not a number"
            ),
        }
    }
}

impl std::error::Error for SummaryError {}

/// A name a caller gave that the store does not hold (ADR yufv). Each case carries the names that
/// are there, sorted, so the caller can choose one.
#[derive(Debug, Clone, PartialEq)]
pub enum LookupError {
    /// No run of the store has this measurement.
    UnknownMeasurement {
        /// The name given.
        name: String,
        /// The measurements the store holds.
        known: Vec<String>,
    },
    /// No run of the measurement has this observation.
    UnknownObservation {
        /// The measurement.
        measurement: String,
        /// The name given.
        name: String,
        /// The observations its runs have.
        known: Vec<String>,
    },
    /// The store could not be read.
    Store(StoreError),
}

impl LookupError {
    /// The names that are there, for an unknown name.
    pub fn known(&self) -> Option<&[String]> {
        match self {
            Self::UnknownMeasurement { known, .. } | Self::UnknownObservation { known, .. } => {
                Some(known)
            }
            Self::Store(_) => None,
        }
    }
}

impl fmt::Display for LookupError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let names = |known: &[String]| {
            if known.is_empty() {
                "none".to_string()
            } else {
                known.join(", ")
            }
        };
        match self {
            Self::UnknownMeasurement { name, known } => write!(
                f,
                "no measurement named '{name}'; the store has: {}",
                names(known)
            ),
            Self::UnknownObservation {
                measurement,
                name,
                known,
            } => write!(
                f,
                "no run of '{measurement}' has the observation '{name}'; its observations are: {}",
                names(known)
            ),
            Self::Store(error) => write!(f, "{error}"),
        }
    }
}

impl std::error::Error for LookupError {}

impl From<StoreError> for LookupError {
    fn from(error: StoreError) -> Self {
        Self::Store(error)
    }
}
