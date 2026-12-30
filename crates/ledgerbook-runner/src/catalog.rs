//! Runner-recorded observation catalog, copy-combination table, and runner-side spec checks.

use ledgerbook::domain::check_name;
use ledgerbook::summary::spread;
use ledgerbook::unit::convertible;
use ledgerbook_spec::{Lifetime, ObserveKind, PredictionSpec, Spec, SpecError};

/// The condition that records the path of the request's body file (ADR 23x5).
pub(crate) const HTTP_BODY_FILE: &str = "http_body_file";

/// The observation names the runner records itself.
pub(crate) const WALL_TIME: &str = "wall_time";
pub(crate) const COMPLETED: &str = "completed";
pub(crate) const PEAK_MEMORY: &str = "peak_memory";
pub(crate) const HTTP_FIRST_BYTE: &str = "http_first_byte";
pub(crate) const HTTP_TOTAL: &str = "http_total";
pub(crate) const SERVICE_READY: &str = "service_ready";
pub(crate) const SERVICE_PEAK_MEMORY: &str = "service_peak_memory";
pub(crate) const SERVICE_PEAK_FOOTPRINT: &str = "service_peak_footprint";
pub(crate) const TREE_PEAK_FOOTPRINT: &str = "tree_peak_footprint";
pub(crate) const COPY_TIME_MEDIAN: &str = "copy_time_median";
pub(crate) const COPY_TIME_MAX: &str = "copy_time_max";
pub(crate) const COPIES_PASSED: &str = "copies_passed";
pub(crate) const MS: &str = "ms";
/// The unit of `copies_passed`.
pub(crate) const COPIES_UNIT: &str = "copies";
pub(crate) const MIB: &str = "MiB";
pub(crate) const BYTES: &str = "bytes";

/// An observation the runner records itself in a spec run, besides what the command prints. The
/// table [`RECORDED`] is what `ledgerbook schema` lists, and a test keeps it equal to what the
/// runner records, so it cannot drift.
pub struct Recorded {
    /// The observation's name.
    pub name: &'static str,
    /// `number` or `flag`.
    pub kind: &'static str,
    /// The unit of a number. Flags have none.
    pub unit: Option<&'static str>,
    /// Which way a number is better, `lower` or `higher`, and `none` for a flag.
    pub better: &'static str,
    /// Whether it is recorded by a spec with `copies`, by one without, or by both (ADR dz8c).
    pub copies: CopiesRule,
    /// When the runner records it, for people.
    pub when: &'static str,
    /// The only operating system it is recorded on, as `std::env::consts::OS` names it (such as
    /// `macos`), or `None` when it is recorded on every system.
    pub os: Option<&'static str>,
    /// Whether runs of a spec can record it, on a system where it is recorded: false when the spec
    /// lacks what it measures, such as a command or a request.
    pub in_spec: fn(&Spec) -> bool,
}

impl Recorded {
    /// Whether runs of `spec` record it on this system: the spec has what it measures, and this is
    /// a system it is recorded on.
    pub fn recorded_by(&self, spec: &Spec) -> bool {
        self.os.is_none_or(|os| os == std::env::consts::OS) && (self.in_spec)(spec)
    }
}

/// Whether an observation the runner records is recorded by a spec with `copies`, by one without,
/// or by both (ADR dz8c).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CopiesRule {
    /// By a spec with `copies` and by one without.
    Both,
    /// Only by a spec without `copies`.
    Without,
    /// Only by a spec with `copies`.
    With,
}

impl CopiesRule {
    /// The rule's name, as `ledgerbook schema` prints it: `both`, `without` or `with`.
    pub fn name(self) -> &'static str {
        match self {
            Self::Both => "both",
            Self::Without => "without",
            Self::With => "with",
        }
    }
}

fn has_command_of_one_run(spec: &Spec) -> bool {
    spec.has_command() && !spec.has_lines()
}

fn has_command_without_copies(spec: &Spec) -> bool {
    has_command_of_one_run(spec) && !spec.has_copies()
}

fn has_copies(spec: &Spec) -> bool {
    spec.has_copies()
}

fn always(_: &Spec) -> bool {
    true
}

fn has_run_service(spec: &Spec) -> bool {
    spec.service
        .as_ref()
        .is_some_and(|service| service.lifetime == Lifetime::Run)
}

fn has_service(spec: &Spec) -> bool {
    spec.service.is_some()
}

fn has_request(spec: &Spec) -> bool {
    spec.http.is_some()
}

/// Every observation the runner records itself in a spec run.
pub const RECORDED: &[Recorded] = &[
    Recorded {
        name: WALL_TIME,
        kind: "number",
        unit: Some(MS),
        better: "lower",
        copies: CopiesRule::Both,
        when: "Whenever the command ran: the time from starting it until it ended. With copies: from releasing the copies until the last one ended. Not with output lines, since the time of the process is not the time of one of its runs.",
        os: None,
        in_spec: has_command_of_one_run,
    },
    Recorded {
        name: PEAK_MEMORY,
        kind: "number",
        unit: Some(MIB),
        better: "lower",
        copies: CopiesRule::Without,
        when: "Whenever the command ran, without copies, when sequester gives the figure: the largest resident memory it used. On macOS the kernel's figure also covers the processes the command waited for (sequester ADR k6dh). Not with copies, since one process's memory does not stand for the copies, nor with output lines, since it does not stand for one run.",
        os: None,
        in_spec: has_command_without_copies,
    },
    Recorded {
        name: TREE_PEAK_FOOTPRINT,
        kind: "number",
        unit: Some(MIB),
        better: "lower",
        copies: CopiesRule::Without,
        when: "On macOS only, whenever the command ran, without copies, when sequester gives the figure: the largest, over samples taken every 5 ms while the command ran, of the physical footprint of the command's process and of every process below it by parent id. A lower bound of the tree's peak (sequester ADR k6dh; ledgerbook ADR 23x5).",
        os: Some("macos"),
        in_spec: has_command_without_copies,
    },
    Recorded {
        name: COMPLETED,
        kind: "flag",
        unit: None,
        better: "none",
        copies: CopiesRule::Both,
        when: "Always: true when the service, if any, was ready, the command, if any, exited 0 in time and printed a run (with [[observe]], JSON in which every pointer found a value of its kind), the spec's http request, if any, answered 2xx, and every predictor gave its number. With copies: true only when every copy passed. With output lines: true for a line that is a run (with [[observe]], JSON in which every pointer found a value of its kind); false for a line that is not, and for the one run added when the execution failed, past a limit, printed no line, or its prepare or cleanup failed.",
        os: None,
        in_spec: always,
    },
    Recorded {
        name: SERVICE_READY,
        kind: "number",
        unit: Some(MS),
        better: "lower",
        copies: CopiesRule::Without,
        when: "When the spec's service has lifetime run: the time from starting the service until its ready URL answered 2xx.",
        os: None,
        in_spec: has_run_service,
    },
    Recorded {
        name: SERVICE_PEAK_MEMORY,
        kind: "number",
        unit: Some(MIB),
        better: "lower",
        copies: CopiesRule::Without,
        when: "When the spec has a service, whether the run passed or not, when sequester gives the figure: the largest resident memory of the service's own process, from its start until it was stopped. With a cell lifetime it is the same on every run of the cell. A process the service starts is not counted.",
        os: None,
        in_spec: has_service,
    },
    Recorded {
        name: SERVICE_PEAK_FOOTPRINT,
        kind: "number",
        unit: Some(MIB),
        better: "lower",
        copies: CopiesRule::Without,
        when: "On macOS only, when the spec has a service, whether the run passed or not: the kernel's lifetime peak of the physical footprint of the service's own process, as /usr/bin/time -l reports it, read after it ended. It counts the GPU memory the process held, which resident memory does not. With a cell lifetime it is the same on every run of the cell. A process the service starts is not counted.",
        os: Some("macos"),
        in_spec: has_service,
    },
    Recorded {
        name: HTTP_FIRST_BYTE,
        kind: "number",
        unit: Some(MS),
        better: "lower",
        copies: CopiesRule::Without,
        when: "When the spec has http and the run completed: the time from sending the request until the response headers arrived.",
        os: None,
        in_spec: has_request,
    },
    Recorded {
        name: HTTP_TOTAL,
        kind: "number",
        unit: Some(MS),
        better: "lower",
        copies: CopiesRule::Without,
        when: "When the spec has http and the run completed: the time from sending the request until the whole body was read.",
        os: None,
        in_spec: has_request,
    },
    Recorded {
        name: COPY_TIME_MEDIAN,
        kind: "number",
        unit: Some(MS),
        better: "lower",
        copies: CopiesRule::With,
        when: "With copies: the median of the copies' times, each from the copy's start until it ended.",
        os: None,
        in_spec: has_copies,
    },
    Recorded {
        name: COPY_TIME_MAX,
        kind: "number",
        unit: Some(MS),
        better: "lower",
        copies: CopiesRule::With,
        when: "With copies: the largest of the copies' times, each from the copy's start until it ended.",
        os: None,
        in_spec: has_copies,
    },
    Recorded {
        name: COPIES_PASSED,
        kind: "number",
        unit: Some(COPIES_UNIT),
        better: "higher",
        copies: CopiesRule::With,
        when: "With copies: how many copies passed, each exiting 0 in time and printing a run (with [[observe]], JSON in which every pointer found a value of its kind).",
        os: None,
        in_spec: has_copies,
    },
];

/// How the numbers of the copies are combined (ADR dz8c). For each number observation that every
/// copy that passed gave, in one unit and with one direction, a run with copies records one
/// observation per row: the observation's name followed by the row's suffix, in that unit and with
/// that direction. The table is what `ledgerbook schema` lists, and a test keeps it equal to what a
/// run with copies records.
pub struct Combined {
    /// What follows the observation's name, such as `_median`.
    pub suffix: &'static str,
    /// What the combined number is, for people.
    pub when: &'static str,
    /// Combines the copies' numbers, of which there is at least one.
    pub combine: fn(&[f64]) -> f64,
}

fn median(values: &[f64]) -> f64 {
    spread(values).map_or(f64::NAN, |spread| spread.median)
}

fn largest(values: &[f64]) -> f64 {
    spread(values).map_or(f64::NAN, |spread| spread.max)
}

fn sum(values: &[f64]) -> f64 {
    values.iter().sum()
}

/// Every way the runner combines the numbers of the copies.
pub const COMBINED: &[Combined] = &[
    Combined {
        suffix: "_median",
        when: "The median of the number over the copies that passed.",
        combine: median,
    },
    Combined {
        suffix: "_max",
        when: "The largest of the number over the copies that passed.",
        combine: largest,
    },
    Combined {
        suffix: "_sum",
        when: "The sum of the number over the copies that passed. For memory peaks it is an upper bound of the memory held at one time: the peaks need not coincide.",
        combine: sum,
    },
];

fn valid_numeric_observations(spec: &Spec) -> Vec<&str> {
    let mut names: Vec<&str> = RECORDED
        .iter()
        .filter(|r| r.unit.is_some() && r.recorded_by(spec))
        .map(|r| r.name)
        .chain(spec.observe.iter().filter_map(|o| {
            matches!(o.kind, ObserveKind::Number { .. }).then_some(o.name.as_str())
        }))
        .collect();
    names.sort_unstable();
    names.dedup();
    names
}

fn format_valid_observations(spec: &Spec) -> String {
    let valid = valid_numeric_observations(spec);
    if valid.is_empty() {
        "none".to_string()
    } else {
        valid.join(", ")
    }
}

/// Checks what a spec says about the runner's own observations, which the spec's parser cannot know:
/// a prediction's name is not one the runner records, and its `of` is a number that runs of this
/// spec record, in a unit its prediction converts to. [`crate::Runner::run`] checks it before
/// anything runs; a caller that only reads a spec checks it too, so a spec is refused when it is
/// read.
pub fn check(spec: &Spec) -> Result<(), SpecError> {
    let mut errors: Vec<String> = Vec::new();
    for (index, entry) in spec.observe.iter().enumerate() {
        let name = &entry.name;
        let path = format!("observe[{index}] ('{name}')");
        if is_runner_name(name) {
            errors.push(format!(
                "{path}.name: '{name}' is an observation the runner records"
            ));
        }
        if !spec.has_copies() || !matches!(entry.kind, ObserveKind::Number { .. }) {
            continue;
        }
        for combined in COMBINED {
            let recorded = format!("{name}{}", combined.suffix);
            if check_name(&recorded).is_err() {
                errors.push(format!(
                    "{path}.name: '{name}' is too long: with copies, {recorded} must be an observation name"
                ));
            }
            if is_runner_name(&recorded) {
                errors.push(format!(
                    "{path}.name: with copies, {recorded} is an observation the runner records"
                ));
            }
        }
    }
    for (index, prediction) in spec.predictions.iter().enumerate() {
        let name = &prediction.name;
        let path = format!("prediction[{index}] ('{name}')");
        if is_runner_name(name) {
            errors.push(format!(
                "{path}.name: '{name}' is an observation the runner records"
            ));
        }
        match RECORDED.iter().find(|r| r.name == prediction.of) {
            Some(recorded) => {
                let Some(unit) = recorded.unit else {
                    errors.push(format!(
                        "{path}.of: '{}' is a {}, not a number (valid numeric observations: {})",
                        recorded.name,
                        recorded.kind,
                        format_valid_observations(spec)
                    ));
                    continue;
                };
                if !recorded.recorded_by(spec) {
                    errors.push(format!(
                        "{path}.of: runs of this spec do not record '{}' ({}) (valid numeric observations: {})",
                        recorded.name,
                        recorded.when,
                        format_valid_observations(spec)
                    ));
                    continue;
                }
                if let Err(SpecError::Invalid(detail)) = check_units(prediction, unit) {
                    errors.push(format!("{path}.unit: {detail}"));
                }
            }
            None if !spec.has_command() => {
                errors.push(format!(
                    "{path}.of: '{}' is not an observation the runner records, and the spec has no command to print it (valid numeric observations: {})",
                    prediction.of,
                    format_valid_observations(spec)
                ));
            }
            None if !spec.observe.is_empty() => {
                match spec.observe.iter().find(|o| o.name == prediction.of) {
                    Some(entry) => match &entry.kind {
                        ObserveKind::Number { unit, .. } => {
                            if let Err(SpecError::Invalid(detail)) = check_units(prediction, unit) {
                                errors.push(format!("{path}.unit: {detail}"));
                            }
                        }
                        other => errors.push(format!(
                            "{path}.of: '{}' is a {}, not a number (valid numeric observations: {})",
                            prediction.of,
                            other.name(),
                            format_valid_observations(spec)
                        )),
                    },
                    None => errors.push(format!(
                        "{path}.of: '{}' is neither an observation the runner records nor an [[observe]] entry of the spec (valid numeric observations: {})",
                        prediction.of,
                        format_valid_observations(spec)
                    )),
                }
            }
            // The command prints it; its unit is checked when it does.
            None => {}
        }
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err(SpecError::Invalid(errors.join("; ")))
    }
}

pub(crate) fn check_units(prediction: &PredictionSpec, of_unit: &str) -> Result<(), SpecError> {
    if convertible(&prediction.unit, of_unit) {
        Ok(())
    } else {
        Err(SpecError::Invalid(format!(
            "prediction '{}': its unit '{}' is not the unit '{of_unit}' of '{}', and they are not both memory units (bytes, KiB, MiB, GiB)",
            prediction.name, prediction.unit, prediction.of
        )))
    }
}

pub(crate) fn is_runner_name(name: &str) -> bool {
    RECORDED.iter().any(|recorded| recorded.name == name)
}

/// Why the command's output may not use a name, or `None` when it may: the runner records it, a
/// prediction has it, or, with copies, a name the runner would combine it into is the runner's own
/// or is not a valid name.
pub(crate) fn reserved(spec: &Spec, name: &str) -> Option<String> {
    if is_runner_name(name) || spec.predictions.iter().any(|p| p.name == name) {
        return Some(format!(
            "its output uses the name '{name}', which the runner records"
        ));
    }
    if !spec.has_copies() {
        return None;
    }
    COMBINED.iter().find_map(|row| {
        let combined = format!("{name}{}", row.suffix);
        if is_runner_name(&combined) {
            Some(format!(
                "its output uses the name '{name}', whose {combined} the runner records"
            ))
        } else if check_name(&combined).is_err() {
            Some(format!(
                "its output uses the name '{name}', too long for {combined} to be a name"
            ))
        } else {
            None
        }
    })
}
