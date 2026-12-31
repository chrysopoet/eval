//! The rules of a measurement's workflow that every caller must answer the same (ADR yufv): which
//! batch is the last, what a report says of each group, whether a group drifted, and in which order
//! a spec's runs go.

use crate::domain::{Run, RunId, Value};
use crate::error::SummaryError;
use crate::summary::{self, compare, spread, GroupSummary, Runs};

/// The condition that names the batch a run belongs to: one `spec run`.
pub const BATCH: &str = "batch";

/// A new batch: its id, and the seed a shuffled order draws from when the spec gives none.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Batch {
    /// The id, the condition `batch` of each run: the time the batch started, in UTC, and four hex
    /// digits of the seed, such as `20261206T153012-4f2a`.
    pub id: String,
    /// The seed, from the time and the entropy.
    pub seed: u64,
}

/// A new batch, started at `now_ms` (milliseconds since 1970). `entropy` is any number the caller
/// reads from its system. The same inputs give the same candidate (ADR yufv).
/// Reserve the identifier in the destination before starting a new execution.
pub fn new_batch(now_ms: i64, entropy: u64) -> Batch {
    let seed = (now_ms as u64)
        .wrapping_mul(6_364_136_223_846_793_005)
        .wrapping_add(entropy);
    Batch {
        id: batch_candidate(now_ms, seed, 0),
        seed,
    }
}

/// Enumerate every suffix once for this second. A collision never changes the shuffle seed.
pub fn batch_candidate(now_ms: i64, seed: u64, offset: u16) -> String {
    let t = utc(now_ms);
    format!(
        "{:04}{:02}{:02}T{:02}{:02}{:02}-{:04x}",
        t.year,
        t.month,
        t.day,
        t.hour,
        t.minute,
        t.second,
        ((seed >> 48) as u16).wrapping_add(offset)
    )
}

/// A date and time in UTC.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UtcTime {
    /// The year.
    pub year: i64,
    /// The month, 1 to 12.
    pub month: u8,
    /// The day of the month, 1 to 31.
    pub day: u8,
    /// The hour, 0 to 23.
    pub hour: u8,
    /// The minute, 0 to 59.
    pub minute: u8,
    /// The second, 0 to 59.
    pub second: u8,
    /// The millisecond, 0 to 999.
    pub millisecond: u16,
}

impl std::fmt::Display for UtcTime {
    /// ISO 8601 with milliseconds: `2026-12-06T15:19:36.310Z`.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}.{:03}Z",
            self.year, self.month, self.day, self.hour, self.minute, self.second, self.millisecond
        )
    }
}

/// The date and time, in UTC, of an instant given in milliseconds since 1970, as a run's
/// `recorded_at_ms` is (Howard Hinnant's algorithm for the date).
pub fn utc(ms: i64) -> UtcTime {
    let secs = ms.div_euclid(1000);
    let (days, rest) = (secs.div_euclid(86_400), secs.rem_euclid(86_400));
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    // Every field below is in range by construction, so the casts cannot cut.
    UtcTime {
        year: yoe + era * 400 + i64::from(month <= 2),
        month: month as u8,
        day: day as u8,
        hour: (rest / 3600) as u8,
        minute: (rest % 3600 / 60) as u8,
        second: (rest % 60) as u8,
        millisecond: ms.rem_euclid(1000) as u16,
    }
}

/// The batch of the newest run that has one, among `runs`: what `--batch last` selects. A run is
/// newer when it was recorded later, and, at the same time, when the store gave it a larger id.
pub fn latest_batch(runs: &[Run]) -> Option<String> {
    runs.iter()
        .filter_map(|run| {
            run.data
                .conditions
                .get(BATCH)
                .map(|batch| ((run.data.recorded_at_ms, run.id), batch))
        })
        .max_by_key(|(at, _)| *at)
        .map(|(_, batch)| batch.clone())
}

/// One group's row of a report.
#[derive(Debug, Clone, PartialEq)]
pub struct ReportRow {
    /// The group's summary, as `summary` gives it.
    pub summary: GroupSummary,
    /// Against the baseline: the numeric comparison computed via [`summary::compare_numbers`],
    /// or `None` for the baseline itself or a non-numeric group.
    pub comparison: Option<summary::Comparison>,
    /// Against the baseline: the difference of medians in percent of the baseline's median, or
    /// `None` for the baseline itself, a group with no numbers, a baseline median of 0, or a
    /// non-finite ratio.
    pub percent: Option<f64>,
    /// Against the baseline: whether the difference may be noise (see [`compare`]).
    pub within_spread: Option<bool>,
    /// Whether the group drifted: see [`drift`]. `None` with fewer than [`DRIFT_MIN_NUMBERS`].
    pub drifted: Option<bool>,
    /// How far the later half moved from the earlier one, in percent of the earlier median: see
    /// [`drift`]. `None` when `drifted` is, or the earlier median is 0.
    pub drift_percent: Option<f64>,
}

impl ReportRow {
    /// Eligible runs without a value in a text report. Failed runs excluded by the
    /// caller do not count as missing.
    pub fn missing_texts(&self) -> usize {
        let group = &self.summary;
        group.runs - group.not_completed - group.texts.as_ref().map_or(0, |t| t.total)
    }

    /// Compare complete histograms, including values omitted from a short display.
    pub fn same_text_counts(&self, baseline: &Self) -> Option<bool> {
        if self.missing_texts() > 0 || baseline.missing_texts() > 0 {
            return None;
        }
        Some(self.summary.texts.as_ref()? == baseline.summary.texts.as_ref()?)
    }
}

/// Streaming single-pass accumulator for [`report`].
pub struct ReportScan<'a> {
    observation: &'a str,
    which: Runs,
    summary: summary::SummaryScan<'a>,
    drift_samples: std::collections::BTreeMap<String, Vec<(i64, RunId, f64)>>,
}

impl<'a> ReportScan<'a> {
    /// Start an empty report scan.
    pub fn new(observation: &'a str, which: Runs) -> Self {
        Self {
            observation,
            which,
            summary: summary::SummaryScan::new(observation, which),
            drift_samples: std::collections::BTreeMap::new(),
        }
    }

    /// Visit one row.
    pub fn add(&mut self, run: &Run) {
        self.summary.add(run);
        if self.which == Runs::All || !run.is_failed() {
            for o in &run.data.observations {
                if o.name == self.observation {
                    if let Value::Number { value, .. } = o.value {
                        let key = run.group_key();
                        if let Some(entries) = self.drift_samples.get_mut(key.as_ref()) {
                            entries.push((run.data.recorded_at_ms, run.id, value));
                        } else {
                            self.drift_samples
                                .entry(key.into_owned())
                                .or_default()
                                .push((run.data.recorded_at_ms, run.id, value));
                        }
                    }
                }
            }
        }
    }

    /// Approximate retained heap bytes for the summary and drift time-series buffers.
    pub fn retained_bytes(&self) -> usize {
        let drift_bytes: usize = self
            .drift_samples
            .iter()
            .map(|(k, v)| {
                k.len()
                    + std::mem::size_of::<String>()
                    + v.len() * std::mem::size_of::<(i64, RunId, f64)>()
            })
            .sum();
        self.summary.retained_bytes() + drift_bytes
    }

    /// Visit one row and enforce `limits.max_memory_bytes` against retained state.
    pub fn add_bounded(
        &mut self,
        run: &Run,
        limits: crate::store::ScanLimits,
    ) -> Result<(), crate::error::StoreError> {
        self.add(run);
        limits.check_memory(self.retained_bytes())
    }

    /// Finish the report and compute baseline comparisons and per-group drift.
    pub fn finish(mut self, baseline: Option<&str>) -> Result<Vec<ReportRow>, SummaryError> {
        let groups = self.summary.finish_report()?;
        let base = baseline
            .and_then(|key| groups.iter().find(|group| group.key == key))
            .and_then(|group| group.number.clone());
        let mut rows = Vec::with_capacity(groups.len());
        for group in groups {
            let (comparison, percent, within_spread) = match (&base, &group.number, baseline) {
                (Some(base), Some(numbers), Some(key)) if group.key != key => {
                    let compared = summary::compare_numbers(self.observation, base, numbers)?;
                    let median = base.spread.median;
                    let percent = (median != 0.0)
                        .then(|| compared.difference / median.abs() * 100.0)
                        .filter(|p| p.is_finite());
                    let within = compared.within_spread;
                    (Some(compared), percent, Some(within))
                }
                _ => (None, None, None),
            };
            let drift = group.number.as_ref().and_then(|_| {
                let mut samples = self.drift_samples.remove(&group.key)?;
                drift_from_samples(&mut samples)
            });
            rows.push(ReportRow {
                summary: group,
                comparison,
                percent,
                within_spread,
                drifted: drift.map(|d| d.apart),
                drift_percent: drift.and_then(|d| d.percent),
            });
        }
        Ok(rows)
    }
}

fn drift_from_samples(samples: &mut [(i64, RunId, f64)]) -> Option<Drift> {
    if samples.len() < DRIFT_MIN_NUMBERS {
        return None;
    }
    samples.sort_by_key(|(at, id, _)| (*at, *id));
    let values: Vec<f64> = samples.iter().map(|(_, _, v)| *v).collect();
    let half = values.len() / 2;
    let (earlier, later) = (&values[..half], &values[values.len() - half..]);
    let compared = compare(earlier, later)?;
    let median = spread(earlier)?.median;
    Some(Drift {
        apart: !compared.within_spread,
        percent: (median != 0.0)
            .then(|| compared.difference / median.abs() * 100.0)
            .filter(|p| p.is_finite()),
    })
}

/// Numeric reports compare spreads. Text reports retain groups with no values
/// so the caller can distinguish missing evidence from equal counts.
pub fn report(
    runs: &[Run],
    observation: &str,
    which: Runs,
    baseline: Option<&str>,
) -> Result<Vec<ReportRow>, SummaryError> {
    let mut scan = ReportScan::new(observation, which);
    for run in runs {
        scan.add(run);
    }
    scan.finish(baseline)
}

/// The fewest numbers a group needs for a drift verdict (ADR yufv). Two halves of `h` numbers that
/// did not change fail to overlap by chance in 2 of every C(2h, h) orders: 33% for halves of two,
/// 10% of three, 2.9% of four. Eight is the first size under 5%, and the rank test of `compare`
/// adds at most its own 5% for halves of five or more.
pub const DRIFT_MIN_NUMBERS: usize = 8;

/// How a group's numbers moved while they were recorded.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Drift {
    /// Whether the earlier and the later half differ beyond the noise: the group drifted.
    pub apart: bool,
    /// The later half's median minus the earlier half's, in percent of the earlier median; `None`
    /// when the earlier median is 0.
    pub percent: Option<f64>,
}

/// How the numbers of `observation` in the group `key` moved while they were recorded (ADR yufv,
/// ADR j3at): with at least [`DRIFT_MIN_NUMBERS`], ordered by when they were recorded, whether the
/// earlier and the later half differ beyond the noise (the rule `compare` uses for two groups), and by how
/// much the median moved. `None` with fewer: too few to tell.
pub fn drift(runs: &[Run], key: &str, observation: &str, which: Runs) -> Option<Drift> {
    let mut samples = Vec::new();
    for run in runs {
        if (which == Runs::All || !run.is_failed()) && run.group_key() == key {
            for o in &run.data.observations {
                if o.name == observation {
                    if let Value::Number { value, .. } = o.value {
                        samples.push((run.data.recorded_at_ms, run.id, value));
                    }
                }
            }
        }
    }
    drift_from_samples(&mut samples)
}

/// The order in which a spec runs its cells (ADR yufv).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Order {
    /// Every run of a cell, then the next cell: the order before ADR yufv.
    Cells,
    /// Round after round, each round every cell once, in grid order.
    Interleaved,
    /// As interleaved, each round in an order drawn from the seed.
    Shuffled {
        /// The seed of the draw; the same seed gives the same order.
        seed: u64,
    },
}

impl Order {
    /// The name the spec and the condition `order` use.
    pub fn name(self) -> &'static str {
        match self {
            Order::Cells => "cells",
            Order::Interleaved => "interleaved",
            Order::Shuffled { .. } => "shuffled",
        }
    }
}

/// The runs of a spec in order, as `(cell, repetition)` pairs, repetitions counted from 1. `rounds`
/// is how many runs each cell has. With [`Order::Cells`] each cell's runs come together; otherwise
/// round by round, each round holding every cell once.
pub fn run_order(cells: usize, rounds: u32, order: Order) -> Vec<(usize, u32)> {
    match order {
        Order::Cells => (0..cells)
            .flat_map(|cell| (1..=rounds).map(move |round| (cell, round)))
            .collect(),
        Order::Interleaved => (1..=rounds)
            .flat_map(|round| (0..cells).map(move |cell| (cell, round)))
            .collect(),
        Order::Shuffled { seed } => {
            let mut state = seed ^ 0x9E37_79B9_7F4A_7C15;
            let mut next = move || {
                // splitmix64: a small generator whose sequence depends on the seed alone.
                state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
                let mut z = state;
                z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
                z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
                z ^ (z >> 31)
            };
            let mut runs = Vec::new();
            for round in 1..=rounds {
                let mut order: Vec<usize> = (0..cells).collect();
                for i in (1..order.len()).rev() {
                    let j = (next() % (i as u64 + 1)) as usize;
                    order.swap(i, j);
                }
                runs.extend(order.into_iter().map(|cell| (cell, round)));
            }
            runs
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::{Conditions, Direction, Observation, RunData, RunId};

    #[test]
    fn utc_gives_the_date_and_time_of_an_instant() {
        assert_eq!(utc(0).to_string(), "1970-01-01T00:00:00.000Z");
        assert_eq!(utc(951_782_400_000).to_string(), "2000-02-29T00:00:00.000Z");
        assert_eq!(
            utc(1_796_570_376_310).to_string(),
            "2026-12-06T15:19:36.310Z"
        );
        assert_eq!(utc(-1).to_string(), "1969-12-31T23:59:59.999Z");
    }

    #[test]
    fn a_batch_id_is_its_start_in_utc_and_four_digits_of_its_seed() {
        let batch = new_batch(1_796_570_376_310, 7);
        assert!(batch.id.starts_with("20261206T151936-"), "{}", batch.id);
        assert_eq!(batch.id.len(), "20261206T151936-0000".len());
        assert_eq!(
            new_batch(1_796_570_376_310, 7),
            batch,
            "the same inputs give the same batch"
        );
        assert_ne!(new_batch(1_796_570_376_310, 8).seed, batch.seed);
    }

    fn run(id: i64, group: &str, at: i64, value: f64, batch: Option<&str>) -> Run {
        let mut conditions = Conditions::new();
        if let Some(batch) = batch {
            conditions.insert(BATCH.into(), batch.into());
        }
        Run {
            id: RunId(id),
            data: RunData {
                measurement: "m".into(),
                group: Some(group.into()),
                recorded_at_ms: at,
                conditions,
                observations: vec![Observation {
                    name: "t".into(),
                    value: Value::Number {
                        value,
                        unit: "ms".into(),
                        better: Direction::LowerIsBetter,
                    },
                }],
                raw: None,
            },
        }
    }

    #[test]
    fn the_last_batch_is_the_newest_runs_and_a_tie_goes_to_the_larger_id() {
        let runs = vec![
            run(1, "a", 10, 1.0, Some("one")),
            run(2, "a", 30, 1.0, Some("two")),
            run(3, "a", 20, 1.0, Some("three")),
            run(4, "a", 40, 1.0, None),
        ];
        assert_eq!(latest_batch(&runs).as_deref(), Some("two"));
        let tie = vec![
            run(5, "a", 30, 1.0, Some("x")),
            run(6, "a", 30, 1.0, Some("y")),
        ];
        assert_eq!(latest_batch(&tie).as_deref(), Some("y"));
        assert_eq!(latest_batch(&[run(7, "a", 1, 1.0, None)]), None);
    }

    #[test]
    fn text_comparisons_include_hidden_counts_and_respect_failed_runs() {
        let mut runs = Vec::new();
        for group in ["a", "b"] {
            for i in 0..11 {
                let mut sample = run(runs.len() as i64, group, 0, 0.0, None);
                sample.data.observations[0].value = Value::Text(format!("v{i:02}"));
                runs.push(sample);
            }
        }
        let mut last = run(22, "b", 0, 0.0, None);
        last.data.observations[0].value = Value::Text("z".into());
        last.data.observations.push(Observation {
            name: "completed".into(),
            value: Value::Flag(false),
        });
        runs.push(last);
        let rows = report(&runs, "t", Runs::Completed, Some("a")).unwrap();
        assert_eq!(rows[1].same_text_counts(&rows[0]), Some(true));
        let rows = report(&runs, "t", Runs::All, Some("a")).unwrap();
        assert_eq!(rows[1].same_text_counts(&rows[0]), Some(false));
        runs.push(run(23, "numeric", 0, 0.0, None));
        assert!(matches!(
            report(&runs, "t", Runs::All, None),
            Err(SummaryError::MixedKinds { .. })
        ));
    }

    #[test]
    fn a_report_gives_each_groups_percent_and_verdict_against_the_baseline() {
        let mut runs = vec![];
        for (n, v) in [100.0, 101.0, 102.0].iter().enumerate() {
            runs.push(run(n as i64, "host", n as i64, *v, None));
        }
        for (n, v) in [150.0, 151.0, 152.0].iter().enumerate() {
            runs.push(run(10 + n as i64, "slow", 10 + n as i64, *v, None));
        }
        for (n, v) in [100.5, 101.5, 99.0].iter().enumerate() {
            runs.push(run(20 + n as i64, "same", 20 + n as i64, *v, None));
        }
        let rows = report(&runs, "t", Runs::Completed, Some("host")).unwrap();
        let row = |key: &str| rows.iter().find(|r| r.summary.key == key).unwrap();
        assert_eq!(row("host").percent, None, "the baseline has no difference");
        let slow = row("slow");
        assert!((slow.percent.unwrap() - 49.50495).abs() < 0.001);
        assert_eq!(slow.within_spread, Some(false));
        assert_eq!(row("same").within_spread, Some(true));
        let none = report(&runs, "t", Runs::Completed, None).unwrap();
        assert!(none
            .iter()
            .all(|r| r.percent.is_none() && r.within_spread.is_none()));
    }

    fn group_of(values: &[f64]) -> Vec<Run> {
        values
            .iter()
            .enumerate()
            .map(|(n, v)| run(n as i64, "g", n as i64, *v, None))
            .collect()
    }

    #[test]
    fn a_group_drifts_when_its_earlier_and_later_halves_do_not_overlap() {
        let steady = group_of(&[10.0, 11.0, 10.5, 10.8, 10.2, 10.9, 10.4, 10.7]);
        let verdict = drift(&steady, "g", "t", Runs::Completed).unwrap();
        assert!(!verdict.apart);
        let climbing = group_of(&[10.0, 11.0, 10.5, 10.8, 20.0, 21.0, 20.5, 20.8]);
        let verdict = drift(&climbing, "g", "t", Runs::Completed).unwrap();
        assert!(verdict.apart);
        // The halves' medians are 10.65 and 20.65: the later moved by 10 / 10.65.
        let percent = verdict.percent.unwrap();
        assert!((percent - 10.0 / 10.65 * 100.0).abs() < 1e-9, "{percent}");
        let falling = group_of(&[0.0, 0.0, 0.0, 0.0, -1.0, -1.0, -1.0, -1.0]);
        assert_eq!(
            drift(&falling, "g", "t", Runs::Completed),
            Some(Drift {
                apart: true,
                percent: None
            }),
            "an earlier median of 0 gives no percent"
        );
    }

    #[test]
    fn too_few_numbers_give_no_drift_verdict() {
        let climbing = group_of(&[10.0, 11.0, 20.0, 21.0, 22.0, 23.0, 24.0, 25.0]);
        for n in 0..DRIFT_MIN_NUMBERS {
            assert_eq!(
                drift(&climbing[..n], "g", "t", Runs::Completed),
                None,
                "{n}"
            );
        }
        assert!(drift(&climbing, "g", "t", Runs::Completed).is_some());
    }

    /// The reason for [`DRIFT_MIN_NUMBERS`] (ADR yufv): of every split of eight different numbers
    /// into earlier and later halves of four, as unchanged runs give them, exactly 2 in
    /// C(8, 4) = 70 are flagged (order within each half does not affect `drift`).
    #[test]
    fn unchanged_runs_are_flagged_by_chance_in_2_of_70_orders_at_eight() {
        let (mut flagged, mut total) = (0, 0);
        for mask in 0u8..=u8::MAX {
            if mask.count_ones() != 4 {
                continue;
            }
            let mut values = Vec::with_capacity(8);
            for i in 0..8 {
                if (mask & (1 << i)) != 0 {
                    values.push(f64::from(i + 1));
                }
            }
            for i in 0..8 {
                if (mask & (1 << i)) == 0 {
                    values.push(f64::from(i + 1));
                }
            }
            total += 1;
            if drift(&group_of(&values), "g", "t", Runs::Completed)
                .unwrap()
                .apart
            {
                flagged += 1;
            }
        }
        assert_eq!(total, 70);
        assert_eq!(flagged, 2);
    }

    #[test]
    fn runs_go_cell_by_cell_round_by_round_or_shuffled_by_a_seed() {
        assert_eq!(
            run_order(2, 2, Order::Cells),
            [(0, 1), (0, 2), (1, 1), (1, 2)]
        );
        assert_eq!(
            run_order(2, 2, Order::Interleaved),
            [(0, 1), (1, 1), (0, 2), (1, 2)]
        );
        let shuffled = run_order(5, 3, Order::Shuffled { seed: 7 });
        assert_eq!(
            shuffled,
            run_order(5, 3, Order::Shuffled { seed: 7 }),
            "the same seed, the same order"
        );
        assert_ne!(shuffled, run_order(5, 3, Order::Shuffled { seed: 8 }));
        for round in 1..=3 {
            let mut cells: Vec<usize> = shuffled
                .iter()
                .filter(|(_, r)| *r == round)
                .map(|(c, _)| *c)
                .collect();
            cells.sort_unstable();
            assert_eq!(cells, [0, 1, 2, 3, 4], "every cell once in each round");
        }
    }

    #[test]
    fn report_refuses_mixed_units_and_guards_non_finite_percent_and_drift() {
        let mut other_unit = run(2, "b", 2, 5.0, None);
        other_unit.data.observations[0].value = Value::Number {
            value: 5.0,
            unit: "s".into(),
            better: Direction::LowerIsBetter,
        };
        assert!(matches!(
            report(
                &[run(1, "a", 1, 1.0, None), other_unit],
                "t",
                Runs::All,
                Some("a")
            ),
            Err(SummaryError::MixedUnits { ref observation, .. }) if observation == "t"
        ));

        let mut other_dir = run(2, "b", 2, 5.0, None);
        other_dir.data.observations[0].value = Value::Number {
            value: 5.0,
            unit: "ms".into(),
            better: Direction::HigherIsBetter,
        };
        assert!(matches!(
            report(
                &[run(1, "a", 1, 1.0, None), other_dir],
                "t",
                Runs::All,
                Some("a")
            ),
            Err(SummaryError::MixedUnits { ref observation, .. }) if observation == "t"
        ));

        assert_eq!(
            report(
                &[
                    run(1, "a", 1, -f64::MAX, None),
                    run(2, "b", 2, f64::MAX, None)
                ],
                "t",
                Runs::All,
                Some("a"),
            ),
            Err(SummaryError::OutOfRange("t".into()))
        );

        // Overflowing percent (tiny baseline median, huge difference) yields None instead of inf.
        let rows = report(
            &[run(1, "a", 1, 1e-308, None), run(2, "b", 2, 1e308, None)],
            "t",
            Runs::All,
            Some("a"),
        )
        .unwrap();
        let b = rows.iter().find(|r| r.summary.key == "b").unwrap();
        assert_eq!(b.percent, None);
        assert!(b.comparison.is_some());

        // Drift also guards non-finite percent.
        let extreme_drift = group_of(&[1e-308, 1e-308, 1e-308, 1e-308, 1e308, 1e308, 1e308, 1e308]);
        let verdict = drift(&extreme_drift, "g", "t", Runs::Completed).unwrap();
        assert!(verdict.apart);
        assert_eq!(verdict.percent, None);
    }
}
