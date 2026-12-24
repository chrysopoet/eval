# ADR chrysopoet/ledgerbook/3e7w: pair the runs of two groups by a condition

## Context

[ADR j3at](2026-12-03-153149-j3at-summary-and-compare.md) compares two groups as two samples. Runs that share a session (such as the same task measured under two settings, one after the other) are not independent: a session's own speed moves both of its runs. Unpaired, the difference of two conditions over many sessions can be too small to show: a saving of about 1 % over 138 sessions was not significant unpaired.

## Decision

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
