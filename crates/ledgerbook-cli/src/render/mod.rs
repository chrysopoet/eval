//! Lazy command rendering into the single representation requested by the caller (`text`, `json`,
//! or `markdown`) and direct streaming to stdout without allocating unused representations.

pub mod json;
pub mod markdown;
pub mod text;

use std::collections::{BTreeMap, BTreeSet};
use std::io::{self, Write};
use std::path::Path;
use std::process::ExitCode;

use ledgerbook::domain::{Run, RunId};
use ledgerbook::overview::MeasurementOverview;
use ledgerbook::store::ScanStats;
use ledgerbook::summary::{GroupComparison, GroupSummary};
use ledgerbook_runner::RecordedRun;
use ledgerbook_spec::{Lifetime, Spec, SpecOrder};
use serde_json::{json as json_val, Value as Json};

pub use text::{number_text, p_text, percent_text};

/// Exit code when stdout closes early (e.g. piped to `head`).
pub const EXIT_OUTPUT_CLOSED: u8 = 141;

/// Closed enum values for `required.rule` in `compare` JSON.
pub const RULE_NAMES: &[&str] = &["better", "not_worse"];

/// Closed enum values for `compare.kind` in `compare` JSON.
pub const COMPARE_KINDS: &[&str] = &["number", "predicted", "flag"];

/// Closed enum values for `store.source` in `store` JSON.
pub const STORE_SOURCES: &[&str] = &["standalone", "workspace"];

/// Closed enum values for `spec_checked.output` in `spec check` JSON.
pub const SPEC_OUTPUTS: &[&str] = &["one", "lines", "none"];

/// Closed enum values for `mutation_preview.operation` in `tag`/`rm --dry-run` JSON.
pub const MUTATION_OPERATIONS: &[&str] = &["tag", "untag", "rm"];

/// A command's rendered answer in the single representation the caller requested.
#[derive(Debug)]
pub enum Answer {
    Text(String),
    Json(Json),
}

/// Streams a rendered answer to `writer`. Returns `0` on success, `141` on `BrokenPipe`, and `1`
/// on any other write or flush failure.
pub fn write_answer_to(writer: &mut impl Write, answer: &Answer) -> u8 {
    let result = match answer {
        Answer::Text(text) => writer.write_all(text.as_bytes()),
        Answer::Json(value) => serde_json::to_writer_pretty(&mut *writer, value)
            .map_err(io::Error::from)
            .and_then(|()| writer.write_all(b"\n")),
    }
    .and_then(|()| writer.flush());
    match result {
        Ok(()) => 0,
        Err(error) if error.kind() == io::ErrorKind::BrokenPipe => EXIT_OUTPUT_CLOSED,
        Err(error) => {
            let _ = writeln!(
                io::stderr(),
                "ledgerbook: could not write the result: {error}"
            );
            1
        }
    }
}

/// Streams a rendered answer to locked stdout and returns its process exit code byte.
pub fn write_answer_code(answer: &Answer) -> u8 {
    let mut out = io::stdout().lock();
    write_answer_to(&mut out, answer)
}

/// Writes text to stdout. A closed output, as when piped into `head`, is exit code 141, not a crash.
pub fn write_out(text: &str) -> ExitCode {
    let mut out = io::stdout().lock();
    ExitCode::from(write_answer_to(&mut out, &Answer::Text(text.to_owned())))
}

/// What a comparison may be required to show of a group (ADR j3at).
#[derive(Clone, Copy)]
pub enum Rule {
    /// The verdict names the group as better.
    Better,
    /// The verdict does not name the other group as better.
    NotWorse,
}

impl Rule {
    /// The flag that asks for it.
    pub fn flag(self) -> &'static str {
        match self {
            Rule::Better => "require-better",
            Rule::NotWorse => "require-not-worse",
        }
    }

    /// The name in the JSON and the words of the text line.
    pub(crate) fn name(self) -> (&'static str, &'static str) {
        match self {
            Rule::Better => ("better", "is better"),
            Rule::NotWorse => ("not_worse", "is not worse"),
        }
    }
}

pub fn store_info(source: &str, workspace: Option<&str>, path: &Path, as_json: bool) -> Answer {
    if as_json {
        Answer::Json(json::store_info(source, workspace, path))
    } else {
        Answer::Text(text::store_info(source, workspace, path))
    }
}

pub fn recorded(id: RunId, as_json: bool) -> Answer {
    if as_json {
        Answer::Json(json::recorded(id))
    } else {
        Answer::Text(text::recorded(id))
    }
}

pub fn migration_preview(preview: &ledgerbook_sqlite::MigrationPreview, as_json: bool) -> Answer {
    if as_json {
        Answer::Json(json::migration_preview(preview))
    } else {
        Answer::Text(text::migration_preview(preview))
    }
}

pub fn migration_report(report: &ledgerbook_sqlite::MigrationReport, as_json: bool) -> Answer {
    if as_json {
        Answer::Json(json::migration_report(report))
    } else {
        Answer::Text(text::migration_report(report))
    }
}

pub fn runs(
    runs: &[Run],
    tags: Option<&[BTreeSet<String>]>,
    stats: ScanStats,
    as_json: bool,
) -> Answer {
    if as_json {
        Answer::Json(json::runs(runs, tags, stats))
    } else {
        Answer::Text(text::runs(runs))
    }
}

pub fn run(run: &Run, tags: &BTreeSet<String>, as_json: bool) -> Answer {
    if as_json {
        Answer::Json(json::run(run, tags))
    } else {
        Answer::Text(text::run(run, tags))
    }
}

pub fn summary(
    measurement: &str,
    summaries: &[(String, Vec<GroupSummary>)],
    as_json: bool,
) -> Answer {
    if as_json {
        Answer::Json(json::summary(measurement, summaries))
    } else {
        Answer::Text(text::summary(summaries))
    }
}

pub fn summary_required(
    answer: &mut Answer,
    passed: Option<&ledgerbook::summary::CompletedCheck>,
    one_value: Option<&ledgerbook::summary::OneValueCheck>,
    median_at_most: &[ledgerbook::summary::MedianBoundCheck],
) {
    match answer {
        Answer::Text(out) => text::summary_required(out, passed, one_value, median_at_most),
        Answer::Json(out) => json::summary_required(out, passed, one_value, median_at_most),
    }
}

pub fn measurements(all: &[MeasurementOverview], compact: bool, as_json: bool) -> Answer {
    if as_json {
        Answer::Json(json::measurements(all, compact))
    } else {
        Answer::Text(text::measurements(all, compact))
    }
}

pub fn comparison(
    observation: &str,
    a: &GroupSummary,
    b: &GroupSummary,
    compared: &GroupComparison,
    as_json: bool,
) -> Answer {
    if as_json {
        Answer::Json(json::comparison(observation, a, b, compared))
    } else {
        Answer::Text(text::comparison(observation, a, b, compared))
    }
}

pub fn paired(
    observation: &str,
    key: &str,
    a: &str,
    b: &str,
    analysis: &ledgerbook::pairing::Analysis,
    coverage: bool,
    as_json: bool,
) -> Answer {
    if as_json {
        Answer::Json(json::paired(observation, key, a, b, analysis, coverage))
    } else {
        Answer::Text(text::paired(key, a, b, analysis))
    }
}

pub fn required(
    answer: &mut Answer,
    rule: Rule,
    group: &str,
    met: bool,
    tolerance: Option<f64>,
    selection_winner: Option<Option<&str>>,
) {
    match answer {
        Answer::Text(out) => text::required(out, rule, group, met, tolerance),
        Answer::Json(out) => json::required(out, rule, group, met, tolerance),
    }
    if let Some(winner) = selection_winner {
        crate::verdict::acceptance(answer, group, winner, met);
    }
}

pub(crate) struct CheckedSpec<'a> {
    pub spec: &'a Spec,
    pub hash: &'a str,
    pub cwd: &'a Path,
    pub order: &'static str,
    pub service: Option<String>,
    pub groups: BTreeMap<String, usize>,
    pub warmups: u64,
    pub executions: u64,
    pub recorded: Option<u64>,
    pub cells: Vec<(usize, Json)>,
}

fn hide_args(command: &mut Json) {
    if let Some(args) = command.as_array_mut() {
        for arg in args.iter_mut().skip(1) {
            *arg = json_val!("<redacted>");
        }
    }
}

pub fn spec_checked(
    spec: &Spec,
    hash: &str,
    cwd: &Path,
    mut cells: Vec<(usize, Json)>,
    as_json: bool,
) -> Answer {
    let order = match spec.order {
        SpecOrder::Cells => "cells",
        SpecOrder::Interleaved => "interleaved",
        SpecOrder::Shuffled { seed: Some(_) } => "shuffled (fixed seed)",
        SpecOrder::Shuffled { seed: None } => "shuffled (seed chosen at launch)",
    };
    let service = spec.service.as_ref().map(|s| {
        let lifetime = match s.lifetime {
            Lifetime::Cell => "cell",
            Lifetime::Run => "run",
        };
        format!(
            "{lifetime}, ready within {} ms",
            s.ready_timeout.as_millis()
        )
    });
    let mut groups = BTreeMap::<String, usize>::new();
    for (_, cell) in &mut cells {
        if let Some(group) = cell["group"].as_str() {
            *groups.entry(group.into()).or_default() += 1;
        }
        if let Some(vars) = cell["env"].as_object_mut() {
            for value in vars.values_mut() {
                *value = json_val!("<redacted>");
            }
        }
        for field in ["command", "prepare", "cleanup", "service"] {
            hide_args(&mut cell[field]);
        }
        if let Some(commands) = cell["predictions"].as_object_mut() {
            for command in commands.values_mut() {
                hide_args(command);
            }
        }
    }
    let warmups = cells.len() as u64 * u64::from(spec.warmup);
    let executions = cells.len() as u64 * u64::from(spec.repeat);
    let recorded = (spec.output != ledgerbook_spec::Output::Lines)
        .then(|| u64::from(spec.repeat) * cells.len() as u64);
    let checked = CheckedSpec {
        spec,
        hash,
        cwd,
        order,
        service,
        groups,
        warmups,
        executions,
        recorded,
        cells,
    };
    if as_json {
        Answer::Json(json::spec_checked(checked))
    } else {
        Answer::Text(text::spec_checked(&checked))
    }
}

pub fn spec_run(recorded: &[RecordedRun], batch: &str, as_json: bool) -> Answer {
    if as_json {
        Answer::Json(json::spec_run(recorded, batch))
    } else {
        Answer::Text(text::spec_run(recorded, batch))
    }
}

pub fn report(
    observation: &str,
    baseline: Option<&str>,
    rows: &[ledgerbook::workflow::ReportRow],
    use_markdown: bool,
    as_json: bool,
) -> Answer {
    if as_json {
        return Answer::Json(json::report(observation, baseline, rows));
    }
    if use_markdown {
        Answer::Text(markdown::report(rows, baseline))
    } else {
        Answer::Text(text::report(rows, baseline))
    }
}

pub fn tagged(tag: &str, removed: bool, runs: usize, changed: usize, as_json: bool) -> Answer {
    if as_json {
        Answer::Json(json::tagged(tag, removed, runs, changed))
    } else {
        Answer::Text(text::tagged(tag, removed, runs, changed))
    }
}

pub fn removed(count: usize, as_json: bool) -> Answer {
    if as_json {
        Answer::Json(json::removed(count))
    } else {
        Answer::Text(text::removed(count))
    }
}

pub fn job_started(job: &crate::jobs::Job, as_json: bool) -> Answer {
    if as_json {
        Answer::Json(json::job(job))
    } else {
        Answer::Text(text::job_started(job))
    }
}

pub fn job(job: &crate::jobs::Job, as_json: bool) -> Answer {
    if as_json {
        Answer::Json(json::job(job))
    } else {
        Answer::Text(text::job(job))
    }
}

pub fn jobs(jobs: &[crate::jobs::Job], truncated: bool, as_json: bool) -> Answer {
    if as_json {
        Answer::Json(json::jobs(jobs, truncated))
    } else {
        Answer::Text(text::jobs(jobs))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn write_answer_returns_141_on_broken_pipe_and_1_on_other_io_errors() {
        struct FailingWriter(io::ErrorKind);
        impl Write for FailingWriter {
            fn write(&mut self, _: &[u8]) -> io::Result<usize> {
                Err(io::Error::from(self.0))
            }
            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }
        let text = Answer::Text("hello\n".into());
        let json = Answer::Json(serde_json::json!({"ok": true}));
        assert_eq!(
            write_answer_to(&mut FailingWriter(io::ErrorKind::BrokenPipe), &text),
            EXIT_OUTPUT_CLOSED
        );
        assert_eq!(
            write_answer_to(&mut FailingWriter(io::ErrorKind::BrokenPipe), &json),
            EXIT_OUTPUT_CLOSED
        );
        assert_eq!(
            write_answer_to(&mut FailingWriter(io::ErrorKind::PermissionDenied), &text),
            1
        );
        assert_eq!(
            write_answer_to(&mut FailingWriter(io::ErrorKind::PermissionDenied), &json),
            1
        );
    }

    #[test]
    fn answers_carry_only_the_requested_representation() {
        assert!(matches!(recorded(RunId(7), false), Answer::Text(_)));
        assert!(matches!(recorded(RunId(7), true), Answer::Json(_)));
        assert!(matches!(removed(3, false), Answer::Text(_)));
        assert!(matches!(removed(3, true), Answer::Json(_)));
    }
}
