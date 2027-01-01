//! Spreads, rank and exact tests, intervals, and group comparisons.

mod compare;
mod quantiles;
mod rank;

#[cfg(test)]
mod tests;

pub(crate) use compare::better_for_delta;
pub use compare::{
    better, compare, compare_flags, compare_groups, compare_numbers, compare_predicted, Comparison,
    FlagComparison, GroupComparison, Side, SpreadComparison,
};
pub(crate) use quantiles::prediction_errors;
pub use quantiles::{difference_interval, spread, Spread};
pub use rank::{fisher_exact, rank_test, SIGNIFICANCE};
