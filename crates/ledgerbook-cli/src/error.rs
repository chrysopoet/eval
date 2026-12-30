//! CLI errors. Each has a stable code, for `--json`, and an exit code: 2 when the request was wrong
//! or refused, 1 when something outside the request failed (principle 0005).

use std::borrow::Cow;
use std::fmt;
use std::io;

use ledgerbook::error::{LookupError, RecordError, StoreError, SummaryError, ValidationError};
use ledgerbook::pairing::{PairingError, SignedRankError};
use ledgerbook_json::JsonError;
use ledgerbook_run::MeasureError;
use ledgerbook_spec::SpecError;
use workroom::Error as WorkspaceError;

include!("../../../shared/error_codes.rs");

#[derive(Debug)]
pub enum CliError {
    Usage(String),
    Io(String, io::Error),
    DataDir(io::Error),
    /// The workspace of this directory could not give its store.
    Workspace(WorkspaceError),
    Clock,
    Json(JsonError),
    Store(StoreError),
    Record(RecordError),
    Summary(SummaryError),
    Pairing(PairingError),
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
    pub fn io(context: impl Into<String>, error: io::Error) -> Self {
        Self::Io(context.into(), error)
    }

    pub fn exit_code(&self) -> u8 {
        match self {
            // A run the caller named that does not exist or a query exceeding guardrails is a refused request.
            Self::Store(StoreError::NotFound(_))
            | Self::Store(StoreError::InvalidTag(_))
            | Self::Store(StoreError::LimitExceeded { .. })
            | Self::Record(RecordError::Store(StoreError::NotFound(_)))
            | Self::Record(RecordError::Store(StoreError::InvalidTag(_)))
            | Self::Record(RecordError::Store(StoreError::LimitExceeded { .. })) => 2,
            Self::Io(..)
            | Self::AfterRun(_)
            | Self::DataDir(_)
            | Self::Clock
            | Self::Workspace(WorkspaceError::NoHome | WorkspaceError::Unusable { .. })
            | Self::Record(RecordError::Store(_))
            | Self::Store(_)
            | Self::Pairing(PairingError::SignedRank(SignedRankError::AllocationFailed))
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
            | Self::Pairing(_)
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

    /// Actionable per-code recovery guidance for JSON `error.recovery`.
    pub fn recovery(&self) -> Cow<'_, str> {
        match self {
            Self::Usage(_) | Self::Pairing(PairingError::SameGroup(_)) => {
                Cow::Borrowed("Check command arguments and constraints with `ledgerbook schema`.")
            }
            Self::Io(..) => Cow::Borrowed(
                "Verify file paths, permissions, and available disk space, then retry.",
            ),
            Self::AfterRun(_) => Cow::Borrowed(
                "Inspect program effects and the destination store before retrying.",
            ),
            Self::DataDir(_) => Cow::Borrowed(
                "Check directory permissions for the store path or pass --db PATH.",
            ),
            Self::Clock => Cow::Borrowed("Check the system clock and retry."),
            Self::Json(JsonError::Malformed(_)) => Cow::Borrowed(
                "Validate the run JSON against `ledgerbook schema` (input.run).",
            ),
            Self::Json(JsonError::UnknownKind { .. }) => Cow::Borrowed(
                "Use one of the supported observation kinds (number, flag, text, predicted) from `ledgerbook schema`.",
            ),
            Self::Json(JsonError::UnknownDirection { .. }) => Cow::Borrowed(
                "Use one of the supported directions (lower, higher, none) from `ledgerbook schema`.",
            ),
            Self::Store(StoreError::NotFound(_))
            | Self::Record(RecordError::Store(StoreError::NotFound(_))) => {
                Cow::Borrowed("Run `ledgerbook list` to inspect existing run IDs in this store.")
            }
            Self::Store(StoreError::Unreachable(_))
            | Self::Record(RecordError::Store(StoreError::Unreachable(_))) => Cow::Borrowed(
                "Check `ledgerbook store`, file permissions, or pass --db PATH.",
            ),
            Self::Store(StoreError::CorruptData(_))
            | Self::Record(RecordError::Store(StoreError::CorruptData(_))) => Cow::Borrowed(
                "The SQLite store appears corrupted; inspect a backup or run SQLite integrity checks before retrying.",
            ),
            Self::Store(StoreError::UnsupportedSchema { found, supported })
            | Self::Record(RecordError::Store(StoreError::UnsupportedSchema { found, supported })) => {
                if found < supported {
                    Cow::Borrowed(
                        "Run `ledgerbook migrate --dry-run` to preview, then `ledgerbook migrate` to upgrade the store.",
                    )
                } else {
                    Cow::Borrowed(
                        "Upgrade ledgerbook to a version supporting this store schema or open an older store with --db.",
                    )
                }
            }
            Self::Store(StoreError::LimitExceeded { hint, .. })
            | Self::Record(RecordError::Store(StoreError::LimitExceeded { hint, .. })) => {
                Cow::Borrowed(hint.as_str())
            }
            Self::Record(RecordError::Invalid(
                ValidationError::InvalidName(_) | ValidationError::InvalidFieldName { .. },
            ))
            | Self::Store(StoreError::InvalidTag(_))
            | Self::Record(RecordError::Store(StoreError::InvalidTag(_))) => Cow::Borrowed(
                "Use ASCII letters, digits, '_', '-' or '.' (1 to 128 characters).",
            ),
            Self::Record(RecordError::Invalid(ValidationError::NoObservations)) => Cow::Borrowed(
                "Include at least one observation in the run JSON before recording.",
            ),
            Self::Record(RecordError::Invalid(ValidationError::DuplicateObservation(_))) => {
                Cow::Borrowed(
                    "Ensure every observation name appears at most once per run.",
                )
            }
            Self::Record(RecordError::Invalid(ValidationError::NonFiniteNumber(_))) => {
                Cow::Borrowed("Replace NaN or infinite values with finite JSON numbers.")
            }
            Self::Record(RecordError::Invalid(ValidationError::MissingUnit(_))) => Cow::Borrowed(
                "Provide a non-blank unit for every numeric or predicted observation.",
            ),
            Self::Summary(SummaryError::MixedKinds { .. }) => Cow::Borrowed(
                "Narrow the selection with --batch or --condition so every run records the observation with one kind.",
            ),
            Self::Summary(SummaryError::MixedUnits { .. })
            | Self::Pairing(PairingError::InconsistentUnits { .. }) => Cow::Borrowed(
                "Narrow the selection with --batch or --condition so runs share one unit (or convertible memory units).",
            ),
            Self::Summary(SummaryError::OutOfRange(_))
            | Self::Pairing(PairingError::SignedRank(SignedRankError::NonFiniteDifference)) => {
                Cow::Borrowed(
                    "Inspect the recorded runs with `ledgerbook list` for extreme or overflowed numbers.",
                )
            }
            Self::Summary(SummaryError::ZeroPrediction(_)) => Cow::Borrowed(
                "Inspect predicted observations with `ledgerbook list`; relative error requires non-zero predicted values.",
            ),
            Self::NoFigures(..) | Self::Summary(SummaryError::NoFigures(_)) => Cow::Borrowed(
                "Check failed runs with `ledgerbook list` or pass --include-failed to include failed runs.",
            ),
            Self::NoSuchGroup(..) | Self::Pairing(PairingError::UnknownGroup { .. }) => {
                Cow::Borrowed(
                    "Choose one of the groups listed in `error.known` or inspect `ledgerbook measurement list`.",
                )
            }
            Self::UnknownMeasurement(..) => Cow::Borrowed(
                "Choose a measurement listed in `error.known` or run `ledgerbook measurement list`.",
            ),
            Self::UnknownObservation(..) => Cow::Borrowed(
                "Choose an observation listed in `error.known` or run `ledgerbook measurement list`.",
            ),
            Self::Summary(SummaryError::NotNumeric { .. })
            | Self::Pairing(PairingError::NotNumeric { .. }) => Cow::Borrowed(
                "Choose a numeric observation from `ledgerbook measurement list`.",
            ),
            Self::Summary(SummaryError::NoTolerance(_)) => Cow::Borrowed(
                "Remove --tolerance when comparing flag observations.",
            ),
            Self::Summary(SummaryError::UnitRequired { .. }) => Cow::Borrowed(
                "Append an explicit memory unit (bytes, KiB, MiB, or GiB) to the bound.",
            ),
            Self::Summary(SummaryError::UnitMismatch { .. }) => Cow::Borrowed(
                "Use the observation's unit (or a convertible memory unit) in the bound.",
            ),
            Self::Pairing(PairingError::NoSharedPairs { .. }) => Cow::Borrowed(
                "Verify both groups share values of the --pair-by condition with `ledgerbook list`, or pass --include-failed.",
            ),
            Self::Pairing(PairingError::TooFewDiffering { .. }) => Cow::Borrowed(
                "Record more paired runs with distinct values across groups, or compare unpaired without --pair-by.",
            ),
            Self::Pairing(PairingError::SignedRank(
                SignedRankError::TooManyDiffering { .. } | SignedRankError::Overflow,
            )) => Cow::Borrowed(
                "Narrow the paired selection with --batch or --condition, or compare unpaired without --pair-by.",
            ),
            Self::Pairing(PairingError::SignedRank(SignedRankError::AllocationFailed)) => {
                Cow::Borrowed(
                    "Free memory or narrow the paired selection with --batch or --condition before retrying.",
                )
            }
            Self::Spec(SpecError::Invalid(_)) => Cow::Borrowed(
                "Fix the reported spec fields and validate with `ledgerbook spec check FILE`.",
            ),
            Self::Spec(SpecError::Placeholder { .. }) => Cow::Borrowed(
                "Use one of the grid parameters in `error.known` or add the missing parameter to [grid].",
            ),
            Self::Spec(SpecError::TooLarge(_)) => Cow::Borrowed(
                "Reduce the grid dimensions or split the spec so the total cells stay within the limit.",
            ),
            Self::Spec(SpecError::NameClash(_)) => Cow::Borrowed(
                "Rename the clashing key so only one spec section defines that condition.",
            ),
            Self::Spec(SpecError::NoSuchCell(..)) => Cow::Borrowed(
                "Choose a cell name listed in `error.known` or inspect `ledgerbook spec check FILE`.",
            ),
            Self::SpecUnreadable(..) => {
                Cow::Borrowed("Check that the spec file path exists and is readable.")
            }
            Self::ServiceNotStarted(_) => Cow::Borrowed(
                "Check the [service] command path, permissions, and environment with `ledgerbook spec check FILE`.",
            ),
            Self::SetupFailed(_) => Cow::Borrowed(
                "Fix the failing setup, conditions_from, or digests step and re-run `ledgerbook spec run FILE`.",
            ),
            Self::NotConfirmed => {
                Cow::Borrowed("Review `ledgerbook rm --dry-run` before passing --yes.")
            }
            Self::NoBatch | Self::BatchMissing(..) => {
                Cow::Borrowed("Inspect `ledgerbook measurement list` for available batch IDs.")
            }
            Self::NoSuchJob(_) => Cow::Borrowed("Check `ledgerbook status --all` in the same store."),
            Self::VerdictNotMet(_) | Self::RequirementNotMet(_) => {
                Cow::Borrowed("Inspect the result on stdout and the selected evidence.")
            }
            Self::Measure(MeasureError::Interrupted) => Cow::Borrowed(
                "Inspect already recorded runs with `ledgerbook list` and retry any remaining cells.",
            ),
            Self::Measure(MeasureError::NoCommand) => {
                Cow::Borrowed("Provide a command to execute after `--`.")
            }
            Self::Measure(MeasureError::NotStarted(_)) => {
                Cow::Borrowed("Check that the command binary exists on PATH and is executable.")
            }
            Self::Measure(MeasureError::Failed { .. }) => {
                Cow::Borrowed("Inspect the command's stderr output and fix the failing command.")
            }
            Self::Measure(MeasureError::Output(_)) => Cow::Borrowed(
                "Ensure the command prints a single valid JSON run on stdout (`ledgerbook schema` input.run).",
            ),
            Self::Workspace(WorkspaceError::NoHome) => {
                Cow::Borrowed("Set HOME or pass --db PATH explicitly.")
            }
            Self::Workspace(WorkspaceError::NoWorkspace) => {
                Cow::Borrowed("Run `workroom init` to register a workspace, or pass --db PATH.")
            }
            Self::Workspace(WorkspaceError::NoSuchDirectory(_)) => {
                Cow::Borrowed("Run from an existing directory or pass --db PATH.")
            }
            Self::Workspace(WorkspaceError::Unusable { .. }) => Cow::Borrowed(
                "Repair workspace configuration permissions/files or pass --db PATH.",
            ),
            Self::Workspace(_) => {
                Cow::Borrowed("Check workspace registration with `workroom` or pass --db PATH.")
            }
        }
    }
}

error_codes! {
    CliError;
    CliError::Usage(_) | CliError::Pairing(PairingError::SameGroup(_)) => "usage", CliError::Usage("x".into());
    CliError::Io(..) => "io", CliError::Io("io".into(), io::Error::other("x"));
    CliError::AfterRun(_) => "record_after_run", CliError::AfterRun(StoreError::Unreachable("x".into()));
    CliError::DataDir(_) => "data_dir", CliError::DataDir(io::Error::other("x"));
    CliError::Clock => "clock", CliError::Clock;
    CliError::Json(JsonError::Malformed(_)) => "malformed_run", CliError::Json(JsonError::Malformed("x".into()));
    CliError::Json(JsonError::UnknownKind { .. }) => "unknown_kind", CliError::Json(JsonError::UnknownKind { observation: "x".into(), kind: "y".into() });
    CliError::Json(JsonError::UnknownDirection { .. }) => "unknown_direction", CliError::Json(JsonError::UnknownDirection { observation: "x".into(), direction: "y".into() });
    CliError::Store(StoreError::NotFound(_)) | CliError::Record(RecordError::Store(StoreError::NotFound(_))) => "run_not_found", CliError::Store(StoreError::NotFound(ledgerbook::domain::RunId(1)));
    CliError::Store(StoreError::Unreachable(_)) | CliError::Record(RecordError::Store(StoreError::Unreachable(_))) => "store_unreachable", CliError::Store(StoreError::Unreachable("x".into()));
    CliError::Store(StoreError::CorruptData(_)) | CliError::Record(RecordError::Store(StoreError::CorruptData(_))) => "store_corrupt", CliError::Store(StoreError::CorruptData("x".into()));
    CliError::Store(StoreError::UnsupportedSchema { .. }) | CliError::Record(RecordError::Store(StoreError::UnsupportedSchema { .. })) => "store_schema_unsupported", CliError::Store(StoreError::UnsupportedSchema { found: 2, supported: 1 });
    CliError::Store(StoreError::LimitExceeded { .. }) | CliError::Record(RecordError::Store(StoreError::LimitExceeded { .. })) => "query_limit_exceeded", CliError::Store(StoreError::LimitExceeded { kind: "scanned_rows", limit: 10, observed: 11, hint: "narrow query".into() });
    CliError::Record(RecordError::Invalid(ValidationError::InvalidName(_) | ValidationError::InvalidFieldName { .. })) | CliError::Store(StoreError::InvalidTag(_)) | CliError::Record(RecordError::Store(StoreError::InvalidTag(_))) => "invalid_name", CliError::Record(RecordError::Invalid(ValidationError::InvalidName("x".into())));
    CliError::Record(RecordError::Invalid(ValidationError::NoObservations)) => "no_observations", CliError::Record(RecordError::Invalid(ValidationError::NoObservations));
    CliError::Record(RecordError::Invalid(ValidationError::DuplicateObservation(_))) => "duplicate_observation", CliError::Record(RecordError::Invalid(ValidationError::DuplicateObservation("x".into())));
    CliError::Record(RecordError::Invalid(ValidationError::NonFiniteNumber(_))) => "non_finite_number", CliError::Record(RecordError::Invalid(ValidationError::NonFiniteNumber("x".into())));
    CliError::Record(RecordError::Invalid(ValidationError::MissingUnit(_))) => "missing_unit", CliError::Record(RecordError::Invalid(ValidationError::MissingUnit("x".into())));
    CliError::Summary(SummaryError::MixedKinds { .. }) => "mixed_kinds", CliError::Summary(SummaryError::MixedKinds { observation: "x".into(), detail: "d".into() });
    CliError::Summary(SummaryError::MixedUnits { .. }) | CliError::Pairing(PairingError::InconsistentUnits { .. }) => "mixed_units", CliError::Summary(SummaryError::MixedUnits { observation: "x".into(), detail: "d".into() });
    CliError::Summary(SummaryError::OutOfRange(_)) | CliError::Pairing(PairingError::SignedRank(SignedRankError::NonFiniteDifference)) => "out_of_range", CliError::Summary(SummaryError::OutOfRange("x".into()));
    CliError::Summary(SummaryError::ZeroPrediction(_)) => "zero_prediction", CliError::Summary(SummaryError::ZeroPrediction("x".into()));
    CliError::NoFigures(..) | CliError::Summary(SummaryError::NoFigures(_)) => "no_figures", CliError::NoFigures("x".into(), 1);
    CliError::NoSuchGroup(..) | CliError::Pairing(PairingError::UnknownGroup { .. }) => "no_such_group", CliError::NoSuchGroup("x".into(), vec![]);
    CliError::UnknownMeasurement(..) => "unknown_measurement", CliError::UnknownMeasurement("x".into(), vec![]);
    CliError::UnknownObservation(..) => "unknown_observation", CliError::UnknownObservation("m".into(), "x".into(), vec![]);
    CliError::Summary(SummaryError::NotNumeric { .. }) | CliError::Pairing(PairingError::NotNumeric { .. }) => "not_numeric", CliError::Summary(SummaryError::NotNumeric { observation: "x".into(), found: "flags".into(), group: None });
    CliError::Summary(SummaryError::NoTolerance(_)) => "no_tolerance", CliError::Summary(SummaryError::NoTolerance("x".into()));
    CliError::Summary(SummaryError::UnitRequired { .. }) => "unit_required", CliError::Summary(SummaryError::UnitRequired { observation: "x".into(), unit: "MiB".into() });
    CliError::Summary(SummaryError::UnitMismatch { .. }) => "unit_mismatch", CliError::Summary(SummaryError::UnitMismatch { observation: "x".into(), bound_unit: "s".into(), observation_unit: "ms".into() });
    CliError::Pairing(PairingError::NoSharedPairs { .. }) => "no_shared_pairs", CliError::Pairing(PairingError::NoSharedPairs { key: "k".into(), observation: "x".into(), a: "a".into(), b: "b".into() });
    CliError::Pairing(PairingError::TooFewDiffering { .. }) => "too_few_pairs", CliError::Pairing(PairingError::TooFewDiffering { observation: "x".into(), a: "a".into(), b: "b".into(), key: "k".into(), differing: 0, required: 1 });
    CliError::Pairing(PairingError::SignedRank(SignedRankError::TooManyDiffering { .. } | SignedRankError::Overflow)) => "too_many_pairs", CliError::Pairing(PairingError::SignedRank(SignedRankError::TooManyDiffering { differing: 5000, limit: 4096 }));
    CliError::Pairing(PairingError::SignedRank(SignedRankError::AllocationFailed)) => "out_of_memory", CliError::Pairing(PairingError::SignedRank(SignedRankError::AllocationFailed));
    CliError::Spec(SpecError::Invalid(_)) => "spec_invalid", CliError::Spec(SpecError::Invalid("x".into()));
    CliError::Spec(SpecError::Placeholder { .. }) => "spec_placeholder", CliError::Spec(SpecError::Placeholder { name: "x".into(), field: None, known: vec![] });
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
            Self::Io(context, error) => write!(f, "{context}: {error}"),
            Self::DataDir(error) => write!(f, "could not create the data directory: {error}"),
            Self::Workspace(error) => write!(f, "{}", workspace_message(error)),
            Self::Clock => write!(f, "the system clock is set before 1970"),
            Self::Json(error) => write!(f, "{error}"),
            Self::Store(error) => write!(f, "{error}"),
            Self::Record(error) => write!(f, "{error}"),
            Self::Summary(error) => write!(f, "{error}"),
            Self::Pairing(error) => write!(f, "{error}"),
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
            Self::BatchMissing(id, places) => {
                write!(f, "no batch {id:?} in this store")?;
                for (name, folder) in places {
                    write!(f, ", found in workspace {name} at {folder:?}")?;
                }
                Ok(())
            }
            Self::AfterRun(e) => write!(
                f,
                "the program ran but recording failed: {e}. Check the store and program effects before retrying"
            ),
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
            | Self::Spec(SpecError::NoSuchCell(_, known))
            | Self::Spec(SpecError::Placeholder { known, .. })
            | Self::Pairing(PairingError::UnknownGroup { known, .. }) => Some(known),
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

impl From<PairingError> for CliError {
    fn from(error: PairingError) -> Self {
        Self::Pairing(error)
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
    fn every_example_has_a_non_empty_specific_recovery_hint() {
        for (error, code) in examples() {
            let hint = error.recovery();
            assert!(!hint.trim().is_empty(), "empty recovery for {code}");
            assert!(
                !hint.contains("Check the error code and ledgerbook store before retrying."),
                "generic catch-all recovery for {code}: {hint}"
            );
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
