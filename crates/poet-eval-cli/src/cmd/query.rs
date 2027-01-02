//! Read/query command handlers (`measurement list`, `list`, `show`, `summary`, `report`, `compare`).

use std::collections::{BTreeMap, BTreeSet};

use poet_eval::domain::{Run, RunId};
use poet_eval::error::SummaryError;
use poet_eval::store::{ReadStore, ScanStats};
use poet_eval::summary::{self, GroupSummary, Side};

use crate::cmd::{filter_from, has_figures, which_runs, QueryContext};
use crate::error::{CliError, Unmet};
use crate::render::{self, Answer};
use crate::{selection, verdict, CompareArgs, FilterArgs, ListFilter, ReportArgs, SummaryArgs};

/// How many runs `list` shows unless told otherwise. Listing every run of a large store holds all of
/// them in memory (nearly 1 GiB at 100,000 runs).
const DEFAULT_LIST_LIMIT: usize = 1000;

pub fn measurement_list(
    ctx: &QueryContext,
    filter: ListFilter,
    compact: bool,
) -> Result<Answer, CliError> {
    let (store, file) = ctx.read()?;
    let filter = ctx.resolve_batch(&store, filter.into())?;
    let (all, _) =
        poet_eval::overview::describe_with_stats(&store, &filter_from(&filter)?, ctx.scan_limits)?;
    if all.is_empty() {
        ctx.check_missing_batch(&store, &file, &filter)?;
    }
    Ok(render::measurements(&all, compact, ctx.machine_output))
}

pub fn list(
    ctx: &QueryContext,
    filter: ListFilter,
    limit: Option<u64>,
    all: bool,
) -> Result<Answer, CliError> {
    let (store, file) = ctx.read()?;
    let filter_args = ctx.resolve_batch(&store, filter.into())?;
    let shown = if all {
        None
    } else {
        Some(limit.map_or(DEFAULT_LIST_LIMIT, |n| {
            usize::try_from(n).unwrap_or(usize::MAX)
        }))
    };
    let mut filter = filter_from(&filter_args)?;
    filter.limit = shown;
    let (runs, stats) = store.list_with_stats(&filter, ctx.scan_limits)?;
    if runs.is_empty() && !stats.truncated {
        ctx.check_missing_batch(&store, &file, &filter_args)?;
    }
    if stats.truncated {
        let shown = match runs.len() {
            1 => "the newest run".to_string(),
            n => format!("the newest {n} runs"),
        };
        if !ctx.machine_output {
            eprintln!(
                "poet-eval: showing {shown}; more match (scanned {}). Use --limit N or --all",
                stats.scanned
            );
        }
    }
    let tags = if ctx.machine_output {
        let ids: Vec<RunId> = runs.iter().map(|run| run.id).collect();
        let mut by_id = store.tags_of_many(&ids)?;
        Some(
            runs.iter()
                .map(|run| by_id.remove(&run.id).unwrap_or_default())
                .collect::<Vec<_>>(),
        )
    } else {
        None
    };
    Ok(render::runs(
        &runs,
        tags.as_deref(),
        stats,
        ctx.machine_output,
    ))
}

pub fn show(ctx: &QueryContext, id: i64) -> Result<Answer, CliError> {
    let (store, _) = ctx.read()?;
    let run = store.get(RunId(id))?;
    let tags = store.tags_of(run.id)?;
    Ok(render::run(&run, &tags, ctx.machine_output))
}

pub fn report(ctx: &QueryContext, args: ReportArgs) -> Result<Answer, CliError> {
    let ReportArgs {
        observation,
        baseline,
        markdown,
        group,
        filter,
        include_failed,
    } = args;
    if markdown && ctx.machine_output {
        return Err(CliError::Usage(
            "the argument '--markdown' cannot be used with '--json'; see --help".into(),
        ));
    }
    let (store, file) = ctx.read()?;
    let show_selection = filter.selection;
    let filter = ctx.resolve_batch(&store, filter.into_filter_args(group.into_iter().collect()))?;
    let query = filter_from(&filter)?;
    let which = which_runs(include_failed);
    let mut report_scan = poet_eval::workflow::ReportScan::new(&observation, which);
    let mut selection_scan = show_selection.then(|| selection::SelectionScan::new(include_failed));
    let stats = store.scan_with_stats(&query, ctx.scan_limits, &mut |run| {
        report_scan.add_bounded(run, ctx.scan_limits)?;
        if let Some(sel) = &mut selection_scan {
            sel.add(run);
        }
        Ok(())
    })?;
    if stats.matched == 0 {
        ctx.check_missing_batch(&store, &file, &filter)?;
    }
    let rows = report_scan.finish(baseline.as_deref())?;
    if rows.is_empty() {
        ctx.explain_empty(&store, &filter, Some(&observation))?;
    }
    if let Some(base) = &baseline {
        if !rows.iter().any(|row| row.summary.key == *base) {
            return Err(no_such_group(base, rows.iter().map(|row| &row.summary)));
        }
    }
    for row in rows
        .iter()
        .filter(|row| !ctx.machine_output && row.drifted == Some(true))
    {
        let size = row.drift_percent.map_or(String::new(), |p| {
            format!(", by {}", render::percent_text(p))
        });
        eprintln!(
            "poet-eval: group '{}' drifted{size}: its earlier and later runs differ beyond the noise",
            row.summary.key
        );
    }
    let mut answer = render::report(
        &observation,
        baseline.as_deref(),
        &rows,
        markdown,
        ctx.machine_output,
    );
    if let Some(sel) = &selection_scan {
        sel.attach(
            &filter,
            stats,
            &mut answer,
            std::slice::from_ref(&observation),
            &[],
            &[],
        )?;
        if let Some(base) = rows
            .iter()
            .find(|r| Some(&r.summary.key) == baseline.as_ref())
        {
            for row in rows.iter().filter(|r| r.summary.key != base.summary.key) {
                if base.summary.texts.is_some()
                    || row.summary.texts.is_some()
                    || !has_figures(&base.summary)
                    || !has_figures(&row.summary)
                {
                    continue;
                }
                let test = if let (Some(comparison), Some(number_a), Some(_)) =
                    (&row.comparison, &base.summary.number, &row.summary.number)
                {
                    summary::GroupComparison::Spread(summary::SpreadComparison {
                        comparison: comparison.clone(),
                        better: summary::better(comparison, number_a.better),
                        signed_difference: None,
                    })
                } else {
                    summary::compare_groups(&observation, &base.summary, &row.summary)?
                };
                verdict::compare(&mut answer, &base.summary, &row.summary, &test);
            }
        }
    }
    Ok(answer)
}

pub fn summary(ctx: &QueryContext, args: SummaryArgs) -> Result<Answer, CliError> {
    let SummaryArgs {
        observation,
        groups,
        filter,
        include_failed,
        require_completed,
        require_coverage,
        expect_group,
        require_one_value,
        require_median_at_most,
    } = args;
    let (store, file) = ctx.read()?;
    let show_selection = filter.selection;
    // Deduplicate requested groups while preserving deterministic order.
    let group_set: BTreeSet<String> = groups.into_iter().collect();
    let filter_args = filter.into_filter_args(group_set.iter().cloned().collect());
    let filter = ctx.resolve_batch(&store, filter_args)?;
    let query = filter_from(&filter)?;
    let multi_group = group_set.len() > 1;
    let needs_selection = show_selection || !require_coverage.is_empty();
    let which = which_runs(include_failed);
    let mut single_scan = observation
        .as_deref()
        .map(|name| summary::SummaryScan::new(name, which));
    let mut all_scan = observation
        .is_none()
        .then(|| summary::AllSummaryScan::new(which));
    let mut completed_scan = require_completed.then(summary::CompletedScan::default);
    let mut one_value_scan = require_one_value
        .as_deref()
        .map(|name| summary::OneValueScan::new(name, which));
    // Only create extra SummaryScans when `--observation` is set and a bound names another observation.
    let mut extra_bound_scans = BTreeMap::<String, summary::SummaryScan>::new();
    if let Some(primary) = observation.as_deref() {
        for (bound_obs, _) in &require_median_at_most {
            if bound_obs != primary && !extra_bound_scans.contains_key(bound_obs) {
                extra_bound_scans.insert(
                    bound_obs.clone(),
                    summary::SummaryScan::new(bound_obs, which),
                );
            }
        }
    }
    let mut selection_scan = needs_selection.then(|| selection::SelectionScan::new(include_failed));
    let mut multi_group_matched = 0usize;
    let mut stats = store.scan_with_stats(&query, ctx.scan_limits, &mut |run| {
        if multi_group && !group_set.contains(run.group_key().as_ref()) {
            return Ok(());
        }
        multi_group_matched += 1;
        if let Some(scan) = &mut single_scan {
            scan.add_bounded(run, ctx.scan_limits)?;
        }
        if let Some(scan) = &mut all_scan {
            scan.add_bounded(run, ctx.scan_limits)?;
        }
        if let Some(scan) = &mut completed_scan {
            scan.add(run);
        }
        if let Some(scan) = &mut one_value_scan {
            scan.add(run);
        }
        for scan in extra_bound_scans.values_mut() {
            scan.add_bounded(run, ctx.scan_limits)?;
        }
        if let Some(sel) = &mut selection_scan {
            sel.add(run);
        }
        Ok(())
    })?;
    if multi_group {
        stats.matched = multi_group_matched;
    }
    if stats.matched == 0 {
        ctx.check_missing_batch(&store, &file, &filter)?;
    }
    let summaries = match (observation.as_ref(), single_scan, all_scan) {
        (Some(name), Some(scan), _) => vec![(name.clone(), scan.finish()?)],
        (None, _, Some(scan)) => scan.finish()?,
        _ => Vec::new(),
    };
    let measurement = filter.measurement.as_deref().unwrap_or_default();
    if let Some(name) = require_one_value.as_deref() {
        poet_eval::overview::check_names(&store, measurement, Some(name))?;
    }
    let mut checked_bound_names = BTreeSet::new();
    for (name, _) in &require_median_at_most {
        if checked_bound_names.insert(name.as_str()) {
            poet_eval::overview::check_names(&store, measurement, Some(name))?;
        }
    }
    let mut finished_extra = BTreeMap::<String, Vec<GroupSummary>>::new();
    for (name, scan) in extra_bound_scans {
        finished_extra.insert(name, scan.finish()?);
    }
    let mut median_checks = Vec::with_capacity(require_median_at_most.len());
    for (name, bound) in &require_median_at_most {
        let groups: &[GroupSummary] =
            if let Some(found) = summaries.iter().find(|(obs, _)| obs == name) {
                &found.1
            } else if let Some(found) = finished_extra.get(name) {
                found.as_slice()
            } else {
                &[]
            };
        median_checks.push(summary::check_median_at_most(groups, name, bound)?);
    }
    let passed = completed_scan.map(summary::CompletedScan::finish);
    let one_value = one_value_scan.map(summary::OneValueScan::finish);
    if require_coverage.is_empty() && summaries.iter().all(|(_, groups)| groups.is_empty()) {
        ctx.explain_empty(&store, &filter, observation.as_deref())?;
    }
    let mut answer = render::summary(
        filter.measurement.as_deref().unwrap_or_default(),
        &summaries,
        ctx.machine_output,
    );
    render::summary_required(
        &mut answer,
        passed.as_ref(),
        one_value.as_ref(),
        &median_checks,
    );
    let covered = if let Some(sel) = &selection_scan {
        let names: Vec<_> = summaries.iter().map(|(name, _)| name.clone()).collect();
        sel.attach(
            &filter,
            stats,
            &mut answer,
            &names,
            &expect_group,
            &require_coverage,
        )?
    } else {
        true
    };
    let met = covered
        && passed.as_ref().is_none_or(|c| c.met)
        && one_value.as_ref().is_none_or(|c| c.met)
        && median_checks.iter().all(|c| c.met);
    if met {
        Ok(answer)
    } else {
        Err(CliError::RequirementNotMet(Box::new(answer)))
    }
}

pub fn compare(ctx: &QueryContext, args: CompareArgs) -> Result<Answer, CliError> {
    let CompareArgs {
        observation,
        a,
        b,
        filter,
        include_failed,
        require_better,
        require_not_worse,
        tolerance,
        pair_by,
        pair_coverage,
    } = args;
    if a == b {
        return Err(CliError::Usage("compare needs distinct --a and --b".into()));
    }
    let (rule, wanted) = match (require_better, require_not_worse) {
        (Some(group), _) => (render::Rule::Better, Some(group)),
        (None, group) => (render::Rule::NotWorse, group),
    };
    if let Some(group) = &wanted {
        if group != &a && group != &b {
            return Err(CliError::Usage(format!(
                "--{} names '{group}', which is neither --a '{a}' nor --b '{b}'",
                rule.flag()
            )));
        }
    }
    let (store, file) = ctx.read()?;
    let show_selection = filter.selection;
    let filter = ctx.resolve_batch(&store, filter.into_filter_args(Vec::new()))?;
    let (runs, stats) = store.list_with_stats(&filter_from(&filter)?, ctx.scan_limits)?;
    if runs.is_empty() {
        ctx.check_missing_batch(&store, &file, &filter)?;
    }
    let selection =
        show_selection.then(|| selection::SelectionScan::from_runs(&runs, include_failed));
    if let Some(key) = pair_by {
        return compare_paired(
            &store,
            PairedCompare {
                filter: &filter,
                runs: &runs,
                observation: &observation,
                a: &a,
                b: &b,
                key: &key,
                include_failed,
                coverage: pair_coverage,
                selection: selection.as_ref().map(|sel| (sel, stats)),
                rule,
                wanted,
                as_json: ctx.machine_output,
            },
        );
    }
    summary::check_comparable(&runs, &observation)?;
    let groups = summary::summarise(&runs, &observation, which_runs(include_failed))?;
    if groups.is_empty() {
        ctx.explain_empty(&store, &filter, Some(&observation))?;
    }
    let group_a = find_group(&groups, &a)?;
    let group_b = find_group(&groups, &b)?;
    let compared = summary::compare_groups(&observation, group_a, group_b)
        .map_err(|error| not_comparable(error, group_a, group_b))?;
    let mut answer = render::comparison(
        &observation,
        group_a,
        group_b,
        &compared,
        ctx.machine_output,
    );
    if let Some(sel) = &selection {
        sel.attach(
            &filter,
            stats,
            &mut answer,
            std::slice::from_ref(&observation),
            &[a.clone(), b.clone()],
            &[],
        )?;
        verdict::compare(&mut answer, group_a, group_b, &compared);
    }
    let Some(group) = wanted else {
        return Ok(answer);
    };
    let side = if group == a { Side::A } else { Side::B };
    let met = match (rule, tolerance) {
        (render::Rule::Better, _) => compared.favoured() == Some(side),
        (render::Rule::NotWorse, None) => compared.not_worse(side),
        (render::Rule::NotWorse, Some(percent)) => {
            summary::not_worse_within(&observation, group_a, group_b, &compared, side, percent)?
        }
    };
    let selection_winner = selection.as_ref().map(|_| {
        compared.favoured().map(|s| match s {
            Side::A => a.as_str(),
            Side::B => b.as_str(),
        })
    });
    render::required(&mut answer, rule, &group, met, tolerance, selection_winner);
    if met {
        Ok(answer)
    } else {
        Err(CliError::VerdictNotMet(Box::new(Unmet { group, answer })))
    }
}

struct PairedCompare<'a> {
    filter: &'a FilterArgs,
    runs: &'a [Run],
    observation: &'a str,
    a: &'a str,
    b: &'a str,
    key: &'a str,
    include_failed: bool,
    coverage: bool,
    selection: Option<(&'a selection::SelectionScan, ScanStats)>,
    rule: render::Rule,
    wanted: Option<String>,
    as_json: bool,
}

/// `compare --pair-by KEY`: the runs of `a` and `b` paired by the value of `key`, and
/// the differences of the pairs tested.
fn compare_paired(store: &impl ReadStore, req: PairedCompare<'_>) -> Result<Answer, CliError> {
    let PairedCompare {
        filter,
        runs,
        observation,
        a,
        b,
        key,
        include_failed,
        coverage,
        selection,
        rule,
        wanted,
        as_json,
    } = req;
    let measurement = filter.measurement.as_deref().unwrap_or_default();
    poet_eval::overview::check_names(store, measurement, Some(observation))?;
    let analysis = poet_eval::pairing::analyse(runs, observation, a, b, key, include_failed)?;
    let paired = &analysis.test;
    let mut answer = render::paired(observation, key, a, b, &analysis, coverage, as_json);
    if let Some((selected, stats)) = selection {
        selected.attach(
            filter,
            stats,
            &mut answer,
            &[observation.to_string()],
            &[a.into(), b.into()],
            &[],
        )?;
        verdict::paired(&mut answer, a, b, &analysis);
    }
    let Some(group) = wanted else {
        return Ok(answer);
    };
    let side = if group == a { Side::A } else { Side::B };
    let met = match rule {
        render::Rule::Better => paired.better == Some(side),
        render::Rule::NotWorse => {
            let other = if side == Side::A { Side::B } else { Side::A };
            paired.better != Some(other)
        }
    };
    let selection_winner = selection.as_ref().map(|_| {
        paired.better.map(|s| match s {
            Side::A => a,
            Side::B => b,
        })
    });
    render::required(&mut answer, rule, &group, met, None, selection_winner);
    if met {
        Ok(answer)
    } else {
        Err(CliError::VerdictNotMet(Box::new(Unmet { group, answer })))
    }
}

fn find_group<'a>(groups: &'a [GroupSummary], key: &str) -> Result<&'a GroupSummary, CliError> {
    groups
        .iter()
        .find(|group| group.key == key)
        .ok_or_else(|| no_such_group(key, groups.iter()))
}

/// A group that is not there, with the groups that are.
fn no_such_group<'a>(key: &str, groups: impl Iterator<Item = &'a GroupSummary>) -> CliError {
    CliError::NoSuchGroup(key.to_string(), groups.map(|g| g.key.clone()).collect())
}

/// The library's refusal of a group with no figures, with the group's name and the count of runs
/// left out, so the command can say what to do: pass `--include-failed`.
fn not_comparable(error: SummaryError, a: &GroupSummary, b: &GroupSummary) -> CliError {
    let side = if has_figures(a) { b } else { a };
    match error {
        SummaryError::NoFigures(_) => CliError::NoFigures(side.key.clone(), side.not_completed),
        other => CliError::Summary(other),
    }
}
