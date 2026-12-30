//! CLI errors. Each has a stable code, for `--json`, and an exit code: 2 when the request was wrong
//! or refused, 1 when something outside the request failed (principle 0005).

use std::fmt;
use std::io;

use ledgerbook::error::{LookupError, RecordError, StoreError, SummaryError, ValidationError};
use ledgerbook_json::JsonError;
use ledgerbook_run::MeasureError;
use ledgerbook_spec::SpecError;
use workroom::Error as WorkspaceError;

include!("../../../shared/error_codes.rs");

#[derive(Debug)]
pub enum CliError {
    Usage(String),
    Io(io::Error),
    DataDir(io::Error),
    /// The workspace of this directory could not give its store.
    Workspace(WorkspaceError),
    Clock,
    Json(JsonError),
    Store(StoreError),
    Record(RecordError),
    Summary(SummaryError),
    Measure(MeasureError),
    /// The service program of a spec could not be started.
    ServiceNotStarted(sequester::Error),
    Spec(SpecError),
    /// A spec file cannot be read: its path, and the reason.
    SpecUnreadable(String, io::Error),
    /// A group that is not there: its name, and the groups that are.
    NoSuchGroup(String, Vec<String>),
    /// No run of the store has this measurement: its name, and the measurements there are.
    UnknownMeasurement(String, Vec<String>),
    /// No run of the measurement has this observation: the measurement, the name, and the
    /// observations there are.
    UnknownObservation(String, String, Vec<String>),
    /// A group to compare has no figures of the observation: its name, and how many of its runs
    /// were left out because they did not pass.
    NoFigures(String, usize),
    /// What a spec runs once before its first run failed (ADR yufv): the reason.
    SetupFailed(String),
    /// Removing runs was not confirmed: no terminal to ask and no `--yes`, or a wrong answer.
    NotConfirmed,
    /// `--batch last` found no run of the measurement with a batch.
    NoBatch,
    /// The program has finished but the store did not accept its result.
    AfterRun(StoreError),
    /// Exact identifier absent locally, with registered workspaces containing it.
    BatchMissing(String, Vec<(String, String)>),
    /// `status` was asked about a job that is not there.
    NoSuchJob(String),
    /// `compare --require-better` or `--require-not-worse` found that the verdict did not hold (ADR
    /// j3at). It carries the comparison, which is still printed.
    VerdictNotMet(Box<Unmet>),
    /// `summary --require-completed` or `--require-one-value` found that what it required did not
    /// hold (ADR j3at). It carries the summary, which is still printed.
    RequirementNotMet(Box<crate::output::Answer>),
}

/// A required verdict that did not hold: the group that was to be better, and the whole
/// comparison, so a person sees why.
#[derive(Debug)]
pub struct Unmet {
    pub group: String,
    pub answer: crate::output::Answer,
}

impl CliError {
    pub fn exit_code(&self) -> u8 {
        match self {
            // A run the caller named that does not exist or a query exceeding guardrails is a refused request.
            Self::Store(StoreError::NotFound(_))
            | Self::Store(StoreError::InvalidTag(_))
            | Self::Store(StoreError::LimitExceeded { .. })
            | Self::Record(RecordError::Store(StoreError::NotFound(_)))
            | Self::Record(RecordError::Store(StoreError::InvalidTag(_)))
            | Self::Record(RecordError::Store(StoreError::LimitExceeded { .. })) => 2,
            Self::Io(_)
            | Self::AfterRun(_)
            | Self::DataDir(_)
            | Self::Clock
            | Self::Workspace(WorkspaceError::NoHome | WorkspaceError::Unusable { .. })
            | Self::Record(RecordError::Store(_))
            | Self::Store(_)
            | Self::ServiceNotStarted(_)
            | Self::SetupFailed(_)
            | Self::Measure(
                MeasureError::NotStarted(_) | MeasureError::Failed { .. } | MeasureError::Output(_),
            ) => 1,
            // Interrupted (Ctrl-C), as every product's CLI reports it (principle 0005).
            Self::Measure(MeasureError::Interrupted) => 130,
            Self::Usage(_)
            | Self::Workspace(_)
            | Self::Json(_)
            | Self::Record(RecordError::Invalid(_))
            | Self::Summary(_)
            | Self::Spec(_)
            | Self::SpecUnreadable(..)
            | Self::Measure(MeasureError::NoCommand)
            | Self::NoSuchGroup(..)
            | Self::UnknownMeasurement(..)
            | Self::UnknownObservation(..)
            | Self::NotConfirmed
            | Self::NoBatch
            | Self::BatchMissing(..)
            | Self::NoSuchJob(_)
            | Self::NoFigures(..) => 2,
            // Not a wrong request and not a failure outside it: the measurement says no (ADR j3at).
            Self::VerdictNotMet(_) | Self::RequirementNotMet(_) => 3,
        }
    }
}

error_codes! {
    CliError;
    CliError::Usage(_) => "usage", CliError::Usage("x".into());
    CliError::Io(_) => "io", CliError::Io(io::Error::other("x"));
    CliError::AfterRun(_) => "record_after_run", CliError::AfterRun(StoreError::Unreachable("x".into()));
    CliError::DataDir(_) => "data_dir", CliError::DataDir(io::Error::other("x"));
    CliError::Clock => "clock", CliError::Clock;
    CliError::Json(JsonError::Malformed(_)) => "malformed_run", CliError::Json(JsonError::Malformed("x".into()));
    CliError::Json(JsonError::UnknownKind(_)) => "unknown_kind", CliError::Json(JsonError::UnknownKind("x".into()));
    CliError::Json(JsonError::UnknownDirection(_)) => "unknown_direction", CliError::Json(JsonError::UnknownDirection("x".into()));
    CliError::Store(StoreError::NotFound(_)) | CliError::Record(RecordError::Store(StoreError::NotFound(_))) => "run_not_found", CliError::Store(StoreError::NotFound(ledgerbook::domain::RunId(1)));
    CliError::Store(StoreError::Unreachable(_)) | CliError::Record(RecordError::Store(StoreError::Unreachable(_))) => "store_unreachable", CliError::Store(StoreError::Unreachable("x".into()));
    CliError::Store(StoreError::CorruptData(_)) | CliError::Record(RecordError::Store(StoreError::CorruptData(_))) => "store_corrupt", CliError::Store(StoreError::CorruptData("x".into()));
    CliError::Store(StoreError::UnsupportedSchema { .. }) | CliError::Record(RecordError::Store(StoreError::UnsupportedSchema { .. })) => "store_schema_unsupported", CliError::Store(StoreError::UnsupportedSchema { found: 2, supported: 1 });
    CliError::Store(StoreError::LimitExceeded { .. }) | CliError::Record(RecordError::Store(StoreError::LimitExceeded { .. })) => "query_limit_exceeded", CliError::Store(StoreError::LimitExceeded { kind: "scanned_rows", limit: 10, observed: 11, hint: "narrow query".into() });
    CliError::Record(RecordError::Invalid(ValidationError::InvalidName(_))) | CliError::Store(StoreError::InvalidTag(_)) | CliError::Record(RecordError::Store(StoreError::InvalidTag(_))) => "invalid_name", CliError::Record(RecordError::Invalid(ValidationError::InvalidName("x".into())));
    CliError::Record(RecordError::Invalid(ValidationError::NoObservations)) => "no_observations", CliError::Record(RecordError::Invalid(ValidationError::NoObservations));
    CliError::Record(RecordError::Invalid(ValidationError::DuplicateObservation(_))) => "duplicate_observation", CliError::Record(RecordError::Invalid(ValidationError::DuplicateObservation("x".into())));
    CliError::Record(RecordError::Invalid(ValidationError::NonFiniteNumber(_))) => "non_finite_number", CliError::Record(RecordError::Invalid(ValidationError::NonFiniteNumber("x".into())));
    CliError::Record(RecordError::Invalid(ValidationError::MissingUnit(_))) => "missing_unit", CliError::Record(RecordError::Invalid(ValidationError::MissingUnit("x".into())));
    CliError::Summary(SummaryError::MixedKinds(_)) => "mixed_kinds", CliError::Summary(SummaryError::MixedKinds("x".into()));
    CliError::Summary(SummaryError::MixedUnits(_)) => "mixed_units", CliError::Summary(SummaryError::MixedUnits("x".into()));
    CliError::Summary(SummaryError::OutOfRange(_)) => "out_of_range", CliError::Summary(SummaryError::OutOfRange("x".into()));
    CliError::Summary(SummaryError::ZeroPrediction(_)) => "zero_prediction", CliError::Summary(SummaryError::ZeroPrediction("x".into()));
    CliError::NoFigures(..) | CliError::Summary(SummaryError::NoFigures(_)) => "no_figures", CliError::NoFigures("x".into(), 1);
    CliError::NoSuchGroup(..) => "no_such_group", CliError::NoSuchGroup("x".into(), vec![]);
    CliError::UnknownMeasurement(..) => "unknown_measurement", CliError::UnknownMeasurement("x".into(), vec![]);
    CliError::UnknownObservation(..) => "unknown_observation", CliError::UnknownObservation("m".into(), "x".into(), vec![]);
    CliError::Summary(SummaryError::NotNumeric(_)) => "not_numeric", CliError::Summary(SummaryError::NotNumeric("x".into()));
    CliError::Summary(SummaryError::NoTolerance(_)) => "no_tolerance", CliError::Summary(SummaryError::NoTolerance("x".into()));
    CliError::Summary(SummaryError::UnitRequired(_)) => "unit_required", CliError::Summary(SummaryError::UnitRequired("x".into()));
    CliError::Summary(SummaryError::UnitMismatch(_)) => "unit_mismatch", CliError::Summary(SummaryError::UnitMismatch("x".into()));
    CliError::Spec(SpecError::Invalid(_)) => "spec_invalid", CliError::Spec(SpecError::Invalid("x".into()));
    CliError::Spec(SpecError::Placeholder(_)) => "spec_placeholder", CliError::Spec(SpecError::Placeholder("x".into()));
    CliError::Spec(SpecError::TooLarge(_)) => "spec_too_large", CliError::Spec(SpecError::TooLarge(1001));
    CliError::Spec(SpecError::NameClash(_)) => "spec_name_clash", CliError::Spec(SpecError::NameClash("x".into()));
    CliError::Spec(SpecError::NoSuchCell(..)) => "no_such_cell", CliError::Spec(SpecError::NoSuchCell("x".into(), vec![]));
    CliError::SpecUnreadable(..) => "spec_unreadable", CliError::SpecUnreadable("x".into(), io::Error::other("x"));
    CliError::ServiceNotStarted(_) => "service_not_started", CliError::ServiceNotStarted(sequester::Error::Machine(io::Error::other("x")));
    CliError::SetupFailed(_) => "setup_failed", CliError::SetupFailed("x".into());
    CliError::NotConfirmed => "not_confirmed", CliError::NotConfirmed;
    CliError::NoBatch | CliError::BatchMissing(..) => "no_batch", CliError::NoBatch;
    CliError::NoSuchJob(_) => "no_such_job", CliError::NoSuchJob("x".into());
    CliError::VerdictNotMet(_) => "verdict_not_met", CliError::VerdictNotMet(Box::new(Unmet { group: "x".into(), answer: crate::output::Answer { text: String::new(), json: serde_json::Value::Null } }));
    CliError::RequirementNotMet(_) => "requirement_not_met", CliError::RequirementNotMet(Box::new(crate::output::Answer { text: String::new(), json: serde_json::Value::Null }));
    CliError::Measure(MeasureError::Interrupted) => "interrupted", CliError::Measure(MeasureError::Interrupted);
    CliError::Measure(MeasureError::NoCommand) => "no_command", CliError::Measure(MeasureError::NoCommand);
    CliError::Measure(MeasureError::NotStarted(_)) => "command_not_started", CliError::Measure(MeasureError::NotStarted(sequester::Error::Machine(io::Error::other("x"))));
    CliError::Measure(MeasureError::Failed { .. }) => "command_failed", CliError::Measure(MeasureError::Failed { code: Some(1) });
    CliError::Measure(MeasureError::Output(_)) => "command_output_invalid", CliError::Measure(MeasureError::Output(JsonError::Malformed("x".into())));
    CliError::Workspace(WorkspaceError::NoHome) => "no_home", CliError::Workspace(WorkspaceError::NoHome);
    CliError::Workspace(WorkspaceError::NoWorkspace) => "no_workspace", CliError::Workspace(WorkspaceError::NoWorkspace);
    CliError::Workspace(WorkspaceError::NoSuchDirectory(_)) => "no_such_directory", CliError::Workspace(WorkspaceError::NoSuchDirectory("x".into()));
    CliError::Workspace(WorkspaceError::Unusable { .. }) => "workspaces_unusable", CliError::Workspace(WorkspaceError::unusable("x", &io::Error::other("x")));
    // Only the cases above can come from finding a store. Any other case gets this one code, so a
    // new case cannot go unreported.
    CliError::Workspace(_) => "workspace_refused", CliError::Workspace(WorkspaceError::NoSuchWorkspace("x".into()));
}

impl fmt::Display for CliError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Usage(detail) => write!(f, "{detail}"),
            Self::Io(error) => write!(f, "could not read input: {error}"),
            Self::DataDir(error) => write!(f, "could not create the data directory: {error}"),
            Self::Workspace(error) => write!(f, "{}", workspace_message(error)),
            Self::Clock => write!(f, "the system clock is set before 1970"),
            Self::Json(error) => write!(f, "{error}"),
            Self::Store(error) => write!(f, "{error}"),
            Self::Record(error) => write!(f, "{error}"),
            Self::Summary(error) => write!(f, "{error}"),
            Self::Spec(error) => write!(f, "{error}"),
            Self::SpecUnreadable(path, error) => {
                write!(f, "could not read the spec {path}: {error}")
            }
            Self::Measure(error) => write!(f, "{error}"),
            Self::ServiceNotStarted(error) => {
                write!(f, "the service could not be started: {error}")
            }
            Self::NoSuchGroup(name, known) => write!(
                f,
                "no group named '{name}' has that observation; the groups are: {}",
                names(known)
            ),
            // The core's words, so they are written once.
            Self::UnknownMeasurement(name, known) => LookupError::UnknownMeasurement {
                name: name.clone(),
                known: known.clone(),
            }
            .fmt(f),
            Self::UnknownObservation(measurement, name, known) => {
                LookupError::UnknownObservation {
                    measurement: measurement.clone(),
                    name: name.clone(),
                    known: known.clone(),
                }
                .fmt(f)
            }
            Self::SetupFailed(reason) => write!(f, "{reason}; nothing was recorded"),
            Self::NotConfirmed => write!(
                f,
                "nothing was removed: confirm by typing the number of runs on a terminal, or pass --yes"
            ),
            Self::BatchMissing(id,places)=>{
                write!(f,"no batch {id:?} in this store")?;
                for (name,folder) in places{write!(f,", found in workspace {name} at {folder:?}")?;}
                Ok(())
            }
            Self::AfterRun(e)=>write!(f,"the program ran but recording failed: {e}. Check the store and program effects before retrying"),
            Self::NoBatch => write!(
                f,
                "no run of that measurement has a batch; a batch is recorded by `spec run`"
            ),
            Self::NoSuchJob(id) => write!(f, "no job '{id}'; `ledgerbook status` lists them"),
            Self::VerdictNotMet(unmet) => write!(
                f,
                "the required verdict did not hold for group '{}'; the comparison's `required` line says which rule",
                unmet.group
            ),
            Self::RequirementNotMet(_) => write!(
                f,
                "what the summary was required to show did not hold; its `required` lines say which"
            ),
            Self::NoFigures(name, 0) => {
                write!(f, "group '{name}' has no figures of that observation")
            }
            Self::NoFigures(name, left_out) => {
                write!(
                    f,
                    "group '{name}' has no figures of that observation: its {left_out} runs that did not pass were left out; pass --include-failed to read them"
                )
            }
        }
    }
}

/// Names for a message, or "none".
fn names(known: &[String]) -> String {
    if known.is_empty() {
        "none".to_string()
    } else {
        known.join(", ")
    }
}

impl CliError {
    /// The names that are there, for an error about a name that is not: the JSON error's `known`.
    pub fn known(&self) -> Option<&[String]> {
        match self {
            Self::NoSuchGroup(_, known)
            | Self::UnknownMeasurement(_, known)
            | Self::UnknownObservation(_, _, known)
            | Self::Spec(SpecError::NoSuchCell(_, known)) => Some(known),
            _ => None,
        }
    }
}

/// The message for a workspace error, with what to do next in the words of this command.
fn workspace_message(error: &WorkspaceError) -> String {
    let next = match error {
        WorkspaceError::NoHome => "; use --db to say where the store is",
        WorkspaceError::NoWorkspace => "; run `workroom init` to create one, or use --db",
        _ => "",
    };
    format!("{error}{next}")
}

impl From<io::Error> for CliError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

impl From<WorkspaceError> for CliError {
    fn from(error: WorkspaceError) -> Self {
        Self::Workspace(error)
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

impl From<MeasureError> for CliError {
    fn from(error: MeasureError) -> Self {
        Self::Measure(error)
    }
}

impl From<SpecError> for CliError {
    fn from(error: SpecError) -> Self {
        Self::Spec(error)
    }
}

impl From<LookupError> for CliError {
    fn from(error: LookupError) -> Self {
        match error {
            LookupError::UnknownMeasurement { name, known } => {
                Self::UnknownMeasurement(name, known)
            }
            LookupError::UnknownObservation {
                measurement,
                name,
                known,
            } => Self::UnknownObservation(measurement, name, known),
            LookupError::Store(error) => Self::Store(error),
        }
    }
}

impl From<SummaryError> for CliError {
    fn from(error: SummaryError) -> Self {
        Self::Summary(error)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_example_returns_its_row_code() {
        for (error, code) in examples() {
            assert_eq!(error.code(), code);
        }
    }

    #[test]
    fn the_listed_codes_are_unique_and_are_the_rows() {
        let mut sorted = CODES.to_vec();
        sorted.sort_unstable();
        let before = sorted.len();
        sorted.dedup();
        assert_eq!(sorted.len(), before, "a code appears twice");
        let mut rows: Vec<&str> = examples().into_iter().map(|(_, code)| code).collect();
        rows.sort_unstable();
        assert_eq!(rows, {
            let mut all = CODES.to_vec();
            all.sort_unstable();
            all
        });
    }

    #[test]
    fn codes_are_lower_snake_case() {
        for code in CODES {
            assert!(
                !code.is_empty() && code.chars().all(|c| c.is_ascii_lowercase() || c == '_'),
                "{code}"
            );
        }
    }

    #[test]
    fn a_refused_request_exits_2_and_an_outside_failure_exits_1() {
        assert_eq!(
            CliError::Workspace(WorkspaceError::NoWorkspace).exit_code(),
            2
        );
        assert_eq!(
            CliError::Store(StoreError::NotFound(ledgerbook::domain::RunId(1))).exit_code(),
            2
        );
        assert_eq!(
            CliError::Record(RecordError::Store(StoreError::NotFound(
                ledgerbook::domain::RunId(1)
            )))
            .exit_code(),
            2
        );
        assert_eq!(
            CliError::Store(StoreError::Unreachable("disk".into())).exit_code(),
            1
        );
        assert_eq!(
            CliError::Workspace(WorkspaceError::unusable("x", &io::Error::other("disk")))
                .exit_code(),
            1
        );
        assert_eq!(CliError::Workspace(WorkspaceError::NoHome).exit_code(), 1);
    }
}
