+++
id = "chrysopoet/ledgerbook/summary-and-compare"
area = "interfaces"
needs = ["chrysopoet/ledgerbook/store-and-workspaces", "chrysopoet/ledgerbook/spec-and-runner"]

[[claim]]
id = "c1"
text = "list shows the newest 1,000 runs by default and says what it left out"
check = "test crates/ledgerbook-cli/tests/record_and_list.rs::list_shows_the_newest_1000_by_default_and_says_what_it_left_out"

[[claim]]
id = "c2"
text = "The store returns no more runs than the limit"
check = "test crates/ledgerbook-cli/tests/record_and_list.rs::the_store_itself_holds_no_more_than_the_limit"

[[claim]]
id = "c3"
text = "A predicted value's error is in percent of the predicted number, and the signed error keeps its sign"
check = "test crates/ledgerbook/src/summary/stats.rs::the_error_is_in_percent_of_the_predicted_number_and_the_signed_error_keeps_its_sign"

[[claim]]
id = "c4"
text = "summary reports the spread of a predicted observation's error and signed error"
check = "test crates/ledgerbook-cli/tests/summary.rs::summary_gives_the_error_and_the_signed_error_of_predictions"

[[claim]]
id = "c5"
text = "A predicted value of 0 is refused with its own error code"
check = "test crates/ledgerbook-cli/tests/summary.rs::a_prediction_of_zero_is_refused_with_its_own_code"

[[claim]]
id = "c6"
text = "summary and compare read only runs that did not fail, and count the failed runs as not completed"
check = "test crates/ledgerbook/src/summary/aggregate.rs::numbers_of_failed_runs_are_left_out_and_counted"

[[claim]]
id = "c7"
text = "The all-runs choice reads every run"
check = "test crates/ledgerbook/src/summary/aggregate.rs::all_runs_read_gives_what_it_gave_before"

[[claim]]
id = "c8"
text = "A group whose every run failed is listed with no figures"
check = "test crates/ledgerbook-cli/tests/summary.rs::a_group_whose_every_run_failed_is_listed_and_not_compared"

[[claim]]
id = "c9"
text = "Comparing a group with no figures is no_figures, not mixed_kinds"
check = "test crates/ledgerbook/src/summary/stats.rs::a_group_with_no_figures_is_refused_as_no_figures_not_as_a_mix"

[[claim]]
id = "c10"
text = "A group with only text cannot be compared"
check = "test crates/ledgerbook/src/summary/checks.rs::an_observation_carried_only_as_text_cannot_be_compared"

[[claim]]
id = "c11"
text = "compare judges flags by counts and Fisher's exact p-value"
check = "test crates/ledgerbook/src/summary/stats.rs::the_exact_test_gives_the_tea_tasting_p_value"

[[claim]]
id = "c12"
text = "summary counts each text value per group, largest first, then by text"
check = "test crates/ledgerbook/src/summary/aggregate.rs::text_is_counted_largest_first_then_by_text"

[[claim]]
id = "c13"
text = "Text and a number in one group are mixed kinds"
check = "test crates/ledgerbook/src/summary/aggregate.rs::text_and_a_number_in_one_group_are_mixed_kinds"

[[claim]]
id = "c14"
text = "The verdict names a side for numbers, predictions and flags, and none within the noise"
check = "test crates/ledgerbook/src/summary/stats.rs::the_verdict_names_the_better_side_or_the_larger_share_and_otherwise_none"

[[claim]]
id = "c15"
text = "A required verdict that holds exits 0 and the comparison says so"
check = "test crates/ledgerbook-cli/tests/compare.rs::a_required_verdict_that_holds_exits_0_and_says_so"

[[claim]]
id = "c16"
text = "A required verdict that does not hold prints the comparison, then exits 3 with the code verdict_not_met, and a verdict within the noise does not hold it"
check = "test crates/ledgerbook-cli/tests/compare.rs::a_required_verdict_that_fails_prints_the_comparison_then_exits_3_with_its_code"

[[claim]]
id = "c17"
text = "A required group that is neither --a nor --b is a usage error and nothing is judged"
check = "test crates/ledgerbook-cli/tests/compare.rs::a_required_group_that_is_neither_a_nor_b_is_a_usage_error_and_nothing_is_judged"

[[claim]]
id = "c18"
text = "Without a requirement the answer's required field is null and the exit code is 0 whatever the verdict"
check = "test crates/ledgerbook-cli/tests/compare.rs::compare_without_a_requirement_says_none_in_json_and_exits_0_whatever_the_verdict"

[[claim]]
id = "c19"
text = "For flags the group with the larger share of true is the better one"
check = "test crates/ledgerbook-cli/tests/compare.rs::for_flags_the_group_with_the_larger_share_of_true_is_the_better_one"

[[claim]]
id = "c20"
text = "A program reads which side a verdict names through the library, for predictions and for flags"
check = "test crates/ledgerbook-consumer/tests/consumer.rs::predictions_are_summarised_and_compared_through_the_library"

[[claim]]
id = "c21"
text = "Every run read completed holds only when some run was read and none failed"
check = "test crates/ledgerbook/src/summary/checks.rs::every_run_read_completed_holds_only_when_some_run_was_read_and_none_failed"

[[claim]]
id = "c22"
text = "One value holds when every run read gave the same value, failed runs left out unless every run is read"
check = "test crates/ledgerbook/src/summary/checks.rs::one_value_leaves_out_failed_runs_unless_every_run_is_read"

[[claim]]
id = "c23"
text = "summary --require-completed exits 0 only when none failed, prints the summary either way, and exits 3 with requirement_not_met"
check = "test crates/ledgerbook-cli/tests/summary.rs::summary_requiring_every_run_completed_exits_0_only_when_none_failed_and_prints_the_summary_either_way"

[[claim]]
id = "c24"
text = "summary --require-one-value exits 0 only when every run read, across groups, gave the same value"
check = "test crates/ledgerbook-cli/tests/summary.rs::summary_requiring_one_value_exits_0_only_when_every_run_gave_the_same_value"

[[claim]]
id = "c25"
text = "A required observation the measurement lacks is unknown_observation"
check = "test crates/ledgerbook-cli/tests/summary.rs::summary_requiring_one_value_of_an_observation_the_measurement_lacks_is_refused_by_its_code"

[[claim]]
id = "c26"
text = "A program checks through the library that every run completed and gave one value"
check = "test crates/ledgerbook-consumer/tests/consumer.rs::a_program_checks_through_the_library_that_every_run_completed_and_gave_one_digest"

[[claim]]
id = "c27"
text = "compare --require-not-worse exits 0 for a group that is better or within the noise and 3 for one the other group beats, says its rule in the JSON, and refuses to be given with --require-better"
check = "test crates/ledgerbook-cli/tests/compare.rs::a_group_that_is_better_or_within_the_noise_is_not_worse_and_only_a_worse_one_exits_3"

[[claim]]
id = "c28"
text = "The rank test gives the p-value worked out by hand for small groups, with ties sharing their ranks"
check = "test crates/ledgerbook/src/summary/stats.rs::the_rank_test_matches_counts_worked_out_by_hand"

[[claim]]
id = "c29"
text = "Beyond the counts it is exact for, the normal approximation agrees with the exact count to within 0.01"
check = "test crates/ledgerbook/src/summary/stats.rs::the_normal_approximation_agrees_with_the_exact_count_for_groups_of_fifty"

[[claim]]
id = "c30"
text = "A gain of 6% over 50 runs each whose ranges overlap is beyond the noise, and names the better side"
check = "test crates/ledgerbook/src/summary/stats.rs::a_gain_of_six_percent_over_fifty_runs_overlapping_in_range_is_beyond_the_noise"

[[claim]]
id = "c31"
text = "Groups of three that the rank test cannot tell apart keep the verdict of their ranges"
check = "test crates/ledgerbook/src/summary/stats.rs::groups_of_three_that_the_rank_test_cannot_tell_apart_keep_the_verdict_of_their_ranges"

[[claim]]
id = "c32"
text = "compare gives p_value for numbers and names the better group when the ranges overlap but the ranks are shifted"
check = "test crates/ledgerbook-cli/tests/compare.rs::compare_groups_whose_ranges_overlap_but_whose_ranks_are_shifted_name_the_better_one"

[[claim]]
id = "c33"
text = "The p-value lies in 0 to 1 and does not depend on the order of the numbers or of the groups; a clear shift of many numbers is beyond the noise and a group against itself is not"
check = "test crates/ledgerbook/tests/properties.rs::the_rank_test_gives_a_chance_that_does_not_depend_on_the_order_of_the_numbers"

[[claim]]
id = "c34"
text = "A median bound is met when every group with figures has a median at most the bound, not met when one is over it or none has figures, and refused for an observation that is not numbers"
check = "test crates/ledgerbook/src/summary/checks.rs::a_median_bound_holds_only_when_every_group_with_figures_is_at_or_under_it"

[[claim]]
id = "c35"
text = "A tolerance lets the other group be better by at most that percent of its median, follows the observation's direction, and is refused for flags"
check = "test crates/ledgerbook/src/summary/checks.rs::a_tolerance_allows_the_other_group_better_by_at_most_that_percent_of_its_median"

[[claim]]
id = "c36"
text = "summary --require-median-at-most exits 0 when met and 3 when not, with its result in required.median_at_most, matching the schema"
check = "test crates/ledgerbook-cli/tests/summary.rs::summary_requires_a_median_at_most_a_bound"

[[claim]]
id = "c37"
text = "compare --tolerance with --require-not-worse exits 0 within the tolerance and 3 beyond it; without --require-not-worse, or not above 0, it is a usage error"
check = "test crates/ledgerbook-cli/tests/compare.rs::compare_allows_a_tolerance_with_require_not_worse"

[[claim]]
id = "c38"
text = "A median bound on a memory size without a unit is refused as unit_required, one with a unit is converted to the observation's unit, and a unit that does not convert is refused as unit_mismatch"
check = "test crates/ledgerbook/src/summary/checks.rs::a_median_bound_on_a_memory_size_needs_a_unit_and_is_converted"

[[claim]]
id = "c39"
text = "summary --require-median-at-most takes NUMBER with a unit, exits 2 with unit_required or unit_mismatch, and a bound in bytes against figures in MiB is judged in MiB"
check = "test crates/ledgerbook-cli/tests/summary.rs::a_median_bound_on_a_memory_size_needs_its_unit"

[[claim]]
id = "c40"
text = "The paired test gives the exact two-sided signed-rank probability of the differences of the pairs"
check = "test crates/ledgerbook/src/pairing.rs::every_difference_one_sided_gives_the_exact_probability"

[[claim]]
id = "c41"
text = "compare --pair-by KEY pairs the runs of the two groups by the value of KEY, reports the pairs, their median difference and p-value, and exits 0 for the verdict in text"
check = "test crates/ledgerbook-cli/tests/compare.rs::compare_paired_tests_the_differences_of_the_pairs_and_names_the_better_group"

[[claim]]
id = "c42"
text = "compare --pair-by with --require-better or --require-not-worse exits 0 when the requirement holds and 3 when it does not"
check = "test crates/ledgerbook-cli/tests/compare.rs::compare_paired_requirement_is_an_exit_code"

[[claim]]
id = "c43"
text = "compare --pair-by --json matches the compare_paired output schema, with its required result"
check = "test crates/ledgerbook-cli/tests/compare.rs::compare_paired_json_has_the_schema_shape"

[[claim]]
id = "c44"
text = "compare --pair-by refuses, with a usage error, fewer than six pairs that differ, because the exact two-sided test cannot reach the significance level with fewer"
check = "test crates/ledgerbook-cli/tests/compare.rs::compare_paired_refuses_fewer_than_six_differing_pairs"

[[claim]]
id = "c45"
text = "Reference examples including zero and perfect rates match published interval calculations within a stated tolerance."
check = "test crates/ledgerbook-consumer/tests/interval.rs::reference_intervals"
+++
# Summary, Compare, Bounds, and Paired Tests

## Current State

`list` returns bounded store queries (newest 1,000 runs by default), while `summary` and `compare` aggregate completed runs across numbers, predictions, flags, and text, evaluate statistical verdicts and pass-rate intervals, support paired comparisons, and expose requirement gates with exit code 3 when a measurement does not hold.

### Bounded lists and run selection

- **`list` shows the newest 1,000 matching runs by default** (`--limit N` changes the bound; `--all` reads every match), ordered oldest first. Cuts are never silent: stderr notes omitted runs and JSON carries `truncated: true|false`. The limit lives in the store port `Filter` so the store reads no more runs than it returns.
- **Failed runs are excluded by default.** A run counts as failed when `completed` is `false` (runs without `completed` count as completed). `summary` and `compare` read only non-failed runs for every observation except `completed` itself; `--include-failed` includes all runs. Each group reports `not_completed` alongside `runs`, and a group whose runs all failed is still listed with no figures. The selection rule is owned by `summarise` in the core library.

### Value kinds: predictions, text, flags, and numbers

- **Predictions are summarised as percentage errors:** absolute error `|measured - predicted| / |predicted| * 100` (lower is better) and signed error `(measured - predicted) / |predicted| * 100`. A predicted value of `0` is refused with its own error code, out-of-range errors are refused, and units must match within a group.
- **Text observations are counted per group**, ordered by descending count then lexicographically. Without `--observation`, `summary` summarises every observation in first-seen order via `summarise_all`. Plain single-observation summaries stream borrowed rows through `SummaryScan`. Text output shows up to 10 JSON-quoted values plus `+N more`; JSON carries all distinct values under `texts`. Mixing kinds in one group is `mixed_kinds`.
- **What `compare` judges is decided by `compare_groups` in the core library:** empty groups are `no_figures`, mismatched kinds are `mixed_kinds`, and text groups are `not_numeric`.
- **Flags (including `completed`)** are compared by counts, rates, percentage-point difference, two-sided Fisher's exact test (`p <= 0.05` beyond noise), and the 95% independent Newcombe interval for B minus A (combining opposing Wilson score distances by quadrature without continuity correction, verified to `1e-9` percentage points including zero and perfect rates, while preserving the closed JSON schema).
- **Numbers and prediction errors** are compared by median difference and two-sided Mann-Whitney rank test (exact DP up to 50 vs 50, normal approximation with tie and continuity corrections beyond). A difference is within the noise only when `p > 0.05` and the two ranges overlap, so overlapping 50-run shifts are detected while non-overlapping 3-run groups retain their range verdict.

### Paired comparisons

- **`compare --pair-by KEY`** (for numbers only) pairs group `a` and group `b` by condition `KEY` (taking per-key medians in each group) and runs an exact two-sided Wilcoxon signed-rank test on `b - a` (dropping zero differences, sharing tied ranks, `p > 0.05` within noise).
- Outputs match the `compare_paired` JSON schema and support `--require-better` and `--require-not-worse` (exit 3 when unmet). `--pair-by` rejects `--tolerance` and refuses fewer than 6 differing pairs as a usage error because the exact two-sided test cannot reach `p <= 0.05` with fewer.

### Requirement gates, median bounds, and tolerances

- **Exit code 3 (`verdict_not_met` / `requirement_not_met`)** signals a valid command whose measurement gate did not hold; full output is still printed on stdout. Exit 2 stays for usage/validation errors and exit 1 for external failures.
- **`compare --require-better GROUP`** and **`--require-not-worse GROUP`** (mutually exclusive) map directly to `GroupComparison::favoured` and `GroupComparison::not_worse`.
- **`compare --tolerance PERCENT`** (valid only with `--require-not-worse` and `PERCENT > 0`) still passes when the other group is better by at most `PERCENT`% of its median along the observation's direction (`not_worse_within`). Flags reject tolerances as `no_tolerance`.
- **`summary --require-completed`** (`check_completed`) requires at least one matching run and zero failed runs regardless of `--include-failed`.
- **`summary --require-one-value OBSERVATION`** (`check_one_value`) requires at least one run carrying the observation and identical values across all read groups (`unknown_observation` if absent from the measurement).
- **`summary --require-median-at-most OBSERVATION=NUMBER[UNIT]`** (`check_median_at_most`) requires at least one group with numeric figures and every such group's median to be at most the bound. Memory bounds require an explicit unit (`unit_required`), convert across binary/decimal memory units (`unit_mismatch` otherwise), and reject non-numeric observations as `not_numeric`.

## Rationale & Trade-offs

- **Library-owned rules:** Putting selection, statistical tests, pairing, bounds, and requirement verdicts in `ledgerbook::summary` and `ledgerbook::pairing` guarantees that CLI invocations and embedded library callers always agree, while keeping CLI-specific hints and exit codes in the adapter.
- **Distribution-free tests with zero external math crates:** Mann-Whitney, Fisher's exact test, Wilcoxon signed-rank, and Newcombe-Wilson intervals make no normality assumption on skewed latency/memory data, require no randomness (deterministic verdicts), and avoid extra dependencies.
- **Fixed `0.05` threshold and explicit flags over expression DSLs:** Hard-coding the standard `0.05` threshold while always printing `p_value` avoids arbitrary flag tuning; dedicated requirement flags (`--require-completed`, `--require-one-value`, `--require-median-at-most`, `--require-better`, `--require-not-worse`, `--tolerance`) keep claim checks self-contained without inventing a custom query language.
- **Explicit units on memory bounds:** Bare numeric bounds against MiB-stored values previously caused silent unit-factor mismatches; requiring units on memory bounds eliminates vacuous passes while leaving dimensionless or single-unit bounds concise.

## Verification

Claims `c1`–`c45` cover bounded listing, prediction error spreads, failed-run exclusion, text counting, Fisher's exact test, Mann-Whitney rank test (exact, asymptotic, and property tests), Newcombe-Wilson reference intervals, median bounds with unit conversion, `--tolerance`, `--pair-by` signed-rank tests, and CLI/library requirement gates. Verify via `cr8work adr verify chrysopoet/ledgerbook/summary-and-compare` and the workspace test suite.
