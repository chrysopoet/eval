+++
id = "chrysopoet/ledgerbook/j3at"
area = "interfaces"
needs = ["chrysopoet/ledgerbook/bdbx", "chrysopoet/ledgerbook/dz8c"]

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
+++
# Summary and compare: bounded lists, runs that completed, and every kind of value

## Context

The store only grows: a run is never overwritten, and a single run is removed only by an explicit command ([ADR bdbx](2026-12-03-095415-bdbx-ledgerbook-product.md)). Principle 1 says to measure before optimizing, and principle 4 says to avoid queries over data that grows without bound. A listing that reads every matching run into memory before it prints any grows with the store.

`summary` and `compare` read runs and give a group's spread. They handle more than numbers:

- **Predictions.** A `predicted` observation holds a predicted number, a measured number and a unit. A program that predicts a value and measures it must read back how far its predictions are from what was measured, and a criterion such as "within 5% on 10 points" must be checkable.
- **Failed runs.** A spec records a run that fails, with `completed` false, so that a completion rate can be measured. A failed run keeps what was measured before it failed (wall time, memory, the predictions paired with them), so it skews every observation of its group, not only `completed`.
- **Pass rates.** A pass rate is a count of passes out of a count of runs, and its noise depends on that count. For numbers, a difference is noise unless a rank test, or the ranges not overlapping, says otherwise (below), which does not fit a flag.
- **Numbers over many runs.** Two groups of 50 runs whose ranges overlap can still differ by 6%: a rule that sees only the extremes of each group cannot confirm it, and a gain of that size is the kind a change is made for. The ranges grow with the runs, so more runs make the rule less able to tell.
- **Text.** A spec records text with `[[observe]]` and `kind = "text"`, such as how a probe ended. A measurement has to know, for each group, how many runs gave each text. Counting values per group is what a table tool does for a column of categories, and ledgerbook already keeps the groups, the batches and which runs passed.
- **A check needs an exit code.** A claim of an ADR is checked by a command, and a command's answer is its exit code. `compare` gives its verdict as text and JSON and exits 0 whatever it is, so a claim that one group is better than another would need a script that parses its output. `summary` exits 0 whatever it reads, so a claim that every run passed, or that every install gave one digest, would need one too.
- **Who decides.** The principles say logic another caller would need belongs in the library, and that the command is an adapter. A library's errors say what happened and carry no flag.

## Current State

### Lists are bounded

- **`list` shows the newest 1,000 runs that match, unless told otherwise.** `--limit N` changes the number, and `--all` lists every match. The runs shown are in time order, oldest first.
- **A cut is never silent.** When runs are left out, the standard error says so, and with `--json` the output has `truncated: true`. `truncated` is in every listing, false when nothing was left out.
- **The limit is the store's.** The `Filter` of the store port has a `limit`: the newest runs that match. A store reads no more runs than it returns, so the limit bounds the memory, which a cut made by the caller would not.
- **`summary` and `compare` read every run that matches.** An exact spread needs every value, and the cost is linear in the runs that match. They are not bounded.
- **`--all` is not bounded.** Its help says that all the runs are held in memory.

### The runs a summary reads

- **A run counts as failed** when it has the observation `completed` and it is false. A run with no `completed` observation, such as one made by `record` or `run`, has no notion of failing and always counts. New runs record `completed`. A store written before the rename holds the same flag as `passed`; its records are not edited, and the earlier name is listed under the alternatives of [ADR dz8c](2026-12-03-153149-dz8c-spec-and-runner.md).
- **`summary` and `compare` read only the runs that did not fail,** for every observation but `completed`. `completed` is read over every run, since counting failures is its purpose. `--include-failed` reads every run.
- **What is left out is shown.** Each group of `summary`, and each side of `compare`, gives `not_completed`: how many of its runs were left out, always present, 0 when none. A group whose every run failed is still listed, with no figures, so it is not missing without a reason. `runs` stays the number of runs in the group, failed ones included.
- **The choice of runs is made once, in `summarise`,** which takes it as a type. `compare_groups` takes summaries and follows the choice they were made with, so a caller that wants another choice summarises again. The command only passes the flag.
- **What is recorded is untouched.** `list` and `show` give every run, and a failed run's numbers stay in the store.

### Predictions are read as errors

- **A `predicted` value has two errors,** both in percent of the predicted number:
  - **The error** is `|measured − predicted| / |predicted| × 100`. It is never negative, and lower is better.
  - **The signed error** is `(measured − predicted) / |predicted| × 100`. It is positive when the measured number is higher than the predicted one, so it shows whether predictions run low or high. It has no better direction.
- **`summary`** gives, per group, the spread (count, minimum, median, maximum) of the error and of the signed error, as for numbers. The maximum error is the number to hold against a limit such as 5%.
- **`compare` of two groups** compares their errors as it compares numbers (below): the difference of the medians, whether it is within the noise, and the better side (the lower error) when it is not. It also gives the difference of the medians of the signed errors, which never decides the better side.
- **A predicted value of 0 is refused** with its own error code, because its relative error is not a number. An error too large to be a number is refused as out of range. A group is never summarised with a guess.
- **Units must match** inside a group, as for numbers. A group that mixes `predicted` with numbers or flags of the same observation is `mixed_kinds`.
- **The core owns the rule.** The error and its spread are computed in the `ledgerbook` library crate, so another product reading runs gets the same answer.

### Text is counted

- **`summary` counts a text observation in each group:** every distinct value with the number of runs that gave it, and the total. The values are ordered by count, the largest first, then by value, so the order is the same every time.
- **It reads the runs as for any other kind:** the runs that passed, or every run with `--include-failed`, and only the runs that match the filters. A group whose every run was left out is listed with no figures.
- **Without `--observation`, `summary` summarises every observation of the measurement,** text included, in the order they first appear. With it, only that one. The JSON has one shape, `{ "measurement", "summaries": [ { "observation", "groups" } ] }`, built by the core's `summarise_all`.
- **Reading one observation.** A plain single-observation summary feeds borrowed rows to SummaryScan. Keep counts per group, distinct text counts and the numeric values needed for exact spreads. Queries with selection details or requirements and queries covering every observation still load the selected runs.
- **Text and another kind in one group is `mixed_kinds`,** as numbers and flags in one group are.
- **The library gives it:** `GroupSummary` has `texts`, a `TextSummary` with the total and the counted values. With `--json`, each group has `texts`, null for other kinds, else `{"total": N, "values": [{"value": TEXT, "count": N}]}` with every value. `report` lists a text group with no median, as it does for flags, and its rows carry `texts`.
- **Text output** is `values=` followed by the counts, each value quoted as in JSON, such as `values="fault":3,"exited":1`. At most ten values are shown, then `+N more`.
- **The empty answer** says "a number, flag, text or prediction".

### What `compare` can compare

- **The library decides.** `compare_groups` says whether two groups can be compared, so a library caller and the command give the same answer for the same groups.
  - A group with no figures of any kind (every run was left out, or none carries the observation) is `no_figures`, with a message that names the observation.
  - Two groups that can be compared but are of different kinds (a flag and a number, numbers and predictions) are `mixed_kinds`.
  - A group of text, which has no difference of medians and no pass rate, is `not_numeric` (`SummaryError::NotNumeric`), whatever the other group holds. Two sets of categories are not compared.
- **The command checks only that the groups exist.** It then calls the library, and turns a `not_numeric` refusal into its own error with the group's name and the number of runs left out. The hint to read them with `--include-failed` stays in the command, since the library's error carries no flag.
- **`compare` judges groups of flags,** `completed` included. For each group it takes the runs for which the flag is true and the runs it was read from (`completed=14/15`). It gives both counts and rates, the difference in percentage points, and the p-value of Fisher's exact test, two-sided: the chance, if the two groups share one rate, of a split as uneven as this one or more.
- **The verdict** is `within the noise` when p is above 0.05, and otherwise says which group has the larger share of true. The p-value is always printed, so a reader can judge a result near the line. The 0.05 is a default benchstat uses; there is no flag to change it.
- **There is no minimum number of runs.** The test is exact for any count. A group of three cannot reach p below 0.05 against another of three, and the verdict says so correctly.
- **The rule is the library's.** `--json` gives `kind`, the counts, the rates, the difference and `p_value`, described by `schema` and snapshot-tested. No dependency is added: the test needs the logarithms of factorials, a few lines of code.

### Numbers are compared by a rank test

- **`compare` of two groups of numbers, or of errors, gives the difference of the medians and the p-value of the Mann-Whitney rank test,** two-sided: the chance, if both groups came from one distribution, of ranks as far apart as these or farther. It uses the order of the numbers and not their size, so one slow outlier moves it by one rank, and it assumes no shape of the spread. Ties share the mean of their ranks.
- **The difference is within the noise when p is above 0.05 and the ranges of the two groups overlap.** The 0.05 is the one flags use, with no flag to change it. The ranges are the second rule, for groups too small for the first: three runs each can never reach 0.05, and a verdict that their ranges did not overlap was given before the rank test, and stays. Any group with a p of 0.05 or less is beyond the noise whatever its ranges, so a gain of 6% over 50 runs whose ranges overlap is confirmed.
- **The p-value is exact while the count stays bounded** (50 numbers against 50 and fewer): every way of choosing the smaller group's ranks is counted. Beyond that it is a normal approximation with the correction for ties and for continuity, which agrees with the exact count to within 0.01 at the bound. The test is the library's, in `rank_test`; no dependency is added, since it needs a table of counts and the error function, a few lines each.
- **The same rule decides a report's drift** between the earlier and the later half of a group's numbers, so `compare`, `report` and `drift` agree.
- **`--json` of numbers and predictions gives `p_value`** (null before). `within_spread` keeps its name and its place, because other products read it from the JSON: it is true when the difference is within the noise as above.

### A required verdict

- **`compare --require-better GROUP` turns the verdict into an exit code.** `GROUP` is the group of `--a` or of `--b`; any other name is a usage error (exit 2) and nothing is judged. The requirement holds when the verdict names that group: for numbers and predictions the better side, when the difference is not within the noise and the observation has a direction; for flags the side with the larger share of true, when p is at most 0.05. A verdict within the noise, or one that names no side, does not hold it.
- **`compare --require-not-worse GROUP` holds unless the verdict names the other group as better.** `GROUP` is chosen as for `--require-better`, and the two flags together are a usage error. A group that is better, or within the noise, or whose verdict names no side, is not worse. It is the check that a change made nothing slower: a measured bound that cannot hold a rule of the form "better".
- **The comparison is printed either way,** on standard output, with one more line, `required: GROUP is better: met` or `required: GROUP is not worse: not met`. The JSON has `required`: null when neither flag is given, else `{"group", "rule", "met"}`, with `rule` `better` or `not_worse`.
- **When it does not hold the exit code is 3,** the one product-specific code of ledgerbook: the request was right and nothing outside it failed, the measurement said no. Standard error has the error, `verdict_not_met`, in the usual form. Exit 2 stays for a request that is wrong, and 1 for a failure outside it.
- **The rule is the library's.** `GroupComparison::favoured` gives the side the verdict names, or none, and `GroupComparison::not_worse` says whether it names the other side; a program that reads two groups and a command that exits on them agree. The command only maps the group's name to a side.
- **A claim is then a plain command check,** such as `command ledgerbook compare --measurement M --observation wall_time --a world --b docker --require-better world`.

### Required facts of a summary

- **`summary --require-completed` exits 3 unless at least one run is read and none failed.** A run fails as above: it has `completed` and it is false; a run with no `completed` counts as completed. The runs are the ones the filters match, whatever `--include-failed` says, so a failed run is never hidden from the check. No run read does not hold it, so a filter that matches nothing never passes a check.
- **`summary --require-one-value OBSERVATION` exits 3 unless every run read that carries it gave the same value, across every group, and at least one does,** such as one digest from every install. A value is the whole value: a number with its unit, a flag, a text or a prediction. Failed runs are left out unless `--include-failed`, as for every observation. A name the measurement does not have is `unknown_observation`, exit 2, as for `--observation`.
- **The summary is printed either way,** with a line for each requirement, such as `required: every run completed: not met (1 of 10 runs failed)`. The JSON has `required`: null when neither flag is given, else `{"completed", "one_value"}`, each null when not asked for, else what was found and `met`.
- **When either does not hold the exit code is 3,** with the error `requirement_not_met`: the measurement said no, as for a verdict.
- **The rules are the library's:** `check_completed` and `check_one_value` give `CompletedCheck` and `OneValueCheck`, so a program and the command agree. The command only passes the runs and prints.
- **A claim that every run of a measurement passed is then a plain command check,** such as `command ledgerbook summary --measurement M --require-completed`.

### The interface

The `--json` output of `summary`, `compare` and `report`, and the `schema` document, carry `not_completed`, `texts`, the `required` of a comparison and of a summary, the error codes and the flag comparison. The schema document is snapshot-tested.

## Consequences

**Positive**
- `list` costs the same however large the store grows, and the memory of a listing is bounded unless `--all` asks for everything.
- A failed run does not skew the figures of its group, whatever it measured, and the reader sees how many runs were left out, so a failing measurement is not hidden.
- A predictor's accuracy is read back with `summary`, and two versions of a predictor are compared with `compare`, with the noise stated.
- A pass rate is compared with its counts and its chance, not by eye. A measurement that records how a run ended reads its outcomes with `summary`, without a script.
- The error names the cause, for every caller of the library, and the command holds no rule that another caller would need.
- A claim that one group is better than another is checked by a command with no script, and so a tool that records the results of checks can run it.
- A claim that every run passed, or that every run gave one value, is checked by a command with no script either.

**Negative**
- A script that treats any non-zero exit as a failure of the tool itself sees exit 3 for a verdict that did not hold; the code and the answer on standard output say which it was.
- A script that reads `list --json` gets at most 1,000 runs. It must read `truncated`, or pass `--all`. `--all` on a large store can use gigabytes.
- A summary of a group with failures reports fewer values than runs, which must be read with `not_completed`. The numbers of failed runs can only be seen with `--include-failed` or `show`.
- A value predicted as 0 cannot be summarised.
- The test of flags treats each run as independent. Runs of one case are not: the same case, run again, tends to give the same result, so the p-value is smaller than the evidence deserves. `compare` gives the counts beside it, and the limit is stated in the command's help.
- A text that differs in every run, such as a path or a message, lists as many values as runs. The text output is bounded to ten values; the JSON is as large as the runs `summary` reads.
- `ledgerbook schema` lists more error codes (`no_figures`, `not_numeric`, the prediction codes), and the library has one more variant, `NotNumeric`.

## Alternatives considered

- **Stream the output of `list`.** It changes the store port and the output code, and a failure in the middle leaves a half-written result. Rejected. **Leave it and document the cost:** the unbounded query stays. Rejected. **A limit made by the caller after the store has read every run:** bounds the output but not the memory. Rejected.
- **The signed error alone,** because its median is near 0 when errors cancel, so its maximum cannot be held against a limit. **The error alone,** because it cannot say whether predictions run high or low. **The error in the unit of the observation,** because it is not comparable between observations. Rejected. **Reading the stored runs with a script** is rejected by the project's tool principle.
- **A failed run records no prediction,** which throws away what was measured and still skews wall time and memory. **Leave failed runs in and filter by hand:** `passed` is an observation, not a condition, so there is nothing to filter on. **A flag that leaves them out, off by default:** the default stays wrong. Rejected.
- **A `Runs` parameter on `compare_groups`.** It would be ignored, and it would suggest the choice is made again. Rejected. **Keep `mixed_kinds` for a group with no figures:** it names a cause that did not happen. Rejected.
- **Keep the check of what can be compared in the command,** or **let the library report the left-out count.** Another caller would disagree with the command, and the count needs the hint of what the person should do, which is the command's job. Rejected.
- **A rank test (Mann-Whitney), as benchstat uses, for flags.** A pass or fail has two values, so almost every pair of results is tied. **A chi-squared test:** an approximation that fails when a count is small, and a failure count of 0 to 5 is the usual case. Rejected for flags.
- **The overlap of the ranges alone, for numbers (the rule before).** It cannot confirm a gain of about 6% over 50 runs whose ranges overlap, and the more runs, the wider the ranges. **A rank test alone:** two groups of three can never reach p of 0.05 (the least is 0.1), so a verdict that every other product's three-run measurement had from its ranges would turn into "within the noise". Rejected for the two rules together.
- **A t-test,** which assumes numbers spread like a bell, when timings lean to the slow side with a few long outliers. **A bootstrap of the difference:** it needs random numbers, so the same runs would not always give the same verdict. Rejected.
- **An approximation for every count.** Beyond the counts the exact test is bounded for it is the one used, but below them it is wrong in the tails that decide a verdict. Rejected.
- **A flag for the threshold:** any number is arbitrary, and the p-value is printed for the reader to judge. Rejected.
- **Leave text out, and count with `list --json`,** the script the tools principle rules out. **A separate command, such as `ledgerbook count`:** two commands for one job. **Show only the most frequent value:** a measurement asks whether every run ended the same way. Rejected.
- **Let `compare` judge two groups of texts,** for example with a chi-squared test. Rejected: no measurement asks for it.
- **Make `compare` exit non-zero whenever the groups are not better,** without a flag. Every comparison made to look would fail the script that runs it. **A threshold flag** (`--max-p`, `--min-difference`): any number is arbitrary, and the verdict already has its rule. **`--require-better` taking `a` or `b`** instead of a group's name: a script would have to know the order of its own flags. **A script in each product that reads the JSON:** the work a tool can do, repeated and untested in each. Rejected.
- **For a required summary: a script that pipes `summary --json` into `jq`,** as claims did before: the rule is repeated in each claim, untested, and reads the JSON's layout. **One flag, `--require`, with a small expression language:** a second query language to learn and test, for two checks. **A minimum number of runs** (`--require-runs N`): no claim has needed one; at least one run is required. **Per group rather than across groups for one value:** a check of one group filters with `--group`, and a digest that must match across groups could not be checked. Rejected.
