//! Summaries and comparisons. A group's spread, not a single number, says how much a result varies.

mod aggregate;
mod checks;
mod stats;

pub(crate) use aggregate::summarise_refs;
pub use aggregate::{
    count_completed, summarise, summarise_all, AllSummaryScan, FlagSummary, GroupSummary,
    NumberSummary, PredictedSummary, Runs, SummaryScan, TextCount, TextSummary,
};
pub use checks::{
    check_comparable, check_completed, check_median_at_most, check_one_value, not_worse_within,
    Bound, CompletedCheck, CompletedScan, MedianBoundCheck, OneValueCheck, OneValueScan,
};
pub(crate) use stats::better_for_delta;
pub use stats::{
    better, compare, compare_flags, compare_groups, compare_numbers, compare_predicted,
    difference_interval, fisher_exact, rank_test, spread, Comparison, FlagComparison,
    GroupComparison, Side, Spread, SpreadComparison, SIGNIFICANCE,
};
