+++
id = "chrysopoet/ledgerbook/3e7w"
area = "interfaces"
needs = ["chrysopoet/ledgerbook/j3at"]

[[claim]]
id = "c1"
text = "The paired test gives the exact two-sided signed-rank probability of the differences of the pairs"
check = "test crates/ledgerbook/src/pairing.rs::every_difference_one_sided_gives_the_exact_probability"

[[claim]]
id = "c2"
text = "compare --pair-by KEY pairs the runs of the two groups by the value of KEY, reports the pairs, their median difference and p-value, and exits 0 for the verdict in text"
check = "test crates/ledgerbook-cli/tests/compare.rs::compare_paired_tests_the_differences_of_the_pairs_and_names_the_better_group"

[[claim]]
id = "c3"
text = "compare --pair-by with --require-better or --require-not-worse exits 0 when the requirement holds and 3 when it does not"
check = "test crates/ledgerbook-cli/tests/compare.rs::compare_paired_requirement_is_an_exit_code"

[[claim]]
id = "c4"
text = "compare --pair-by --json matches the compare_paired output schema, with its required result"
check = "test crates/ledgerbook-cli/tests/compare.rs::compare_paired_json_has_the_schema_shape"

[[claim]]
id = "c5"
text = "compare --pair-by refuses, with a usage error, fewer than six pairs that differ, because the exact two-sided test cannot reach the significance level with fewer"
check = "test crates/ledgerbook-cli/tests/compare.rs::compare_paired_refuses_fewer_than_six_differing_pairs"
+++
# pair the runs of two groups by a condition

## Context

[ADR j3at](2026-12-03-153149-j3at-summary-and-compare.md) compares two groups as two samples. Runs that share a session (such as the same task measured under two settings, one after the other) are not independent: a session's own speed moves both of its runs. Unpaired, the difference of two conditions over many sessions can be too small to show: a saving of about 1 % over 138 sessions was not significant unpaired.

## Current State

- **`compare --pair-by KEY`**, for numbers only. The runs of group `a` and group `b` are paired by the value of the condition `KEY`: for each value, the median of a's runs and the median of b's runs. Each pair gives one difference, b minus a.
- **The test is the signed-rank test (Wilcoxon), exact, two-sided**, on the differences. Zero differences are dropped and ties share ranks. The direction is the observation's, as for the other comparisons. Within the noise when the p-value is above 0.05.
- **Its result** is the pairs, the median difference, the p-value, `within_noise` and `better`, in text and in `--json` (the `compare_paired` output of `schema`). `--require-better` and `--require-not-worse` apply as they do for unpaired comparisons, with exit 3 when not met.
- **`--pair-by` is not used with `--tolerance`**, which is refused as a usage error.
- **Fewer than six pairs that differ are refused** as a usage error. With fewer, the smallest exact two-sided p-value is above 0.05, so the test cannot show a difference, and a `--require-better` or `--require-not-worse` would pass on no evidence. The refusal names the count.
- **The rules are in the library,** `ledgerbook::pairing`, and the command calls them.

## Consequences

- A comparison of conditions over sessions has the power of the paired test. Unpaired `compare` is unchanged.
- The `schema` document gains the `compare_paired` output, and its snapshot changes.
- Pairs are by one condition only. Pairing by two conditions, or by an unpaired run's order, is not offered: no claim needs it yet.

## Alternatives considered

- **Keep unpaired comparisons and record more sessions.** The saving of a condition is small against the spread of the sessions; more sessions cost more runs of the same tasks. Rejected.
- **A paired t-test.** It assumes the differences are normal, which the small number of sessions does not give. The signed-rank test makes no such assumption. Rejected.
- **A script that pairs the runs and runs a statistics package.** A check outside the product, which the tools principle rules out. Rejected.
