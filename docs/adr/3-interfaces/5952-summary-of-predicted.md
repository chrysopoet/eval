+++
id = "5952"
title = "Summary and compare read predictions as errors"
date = 2026-12-03
needs = ["bdbx", "jxhm", "sf4c"]
amends = []
supersedes = []

[[claims]]
id = "c1"
text = "A predicted value's error is in percent of the predicted number, and the signed error keeps its sign"
check = "test crates/ledgerbook/src/summary.rs::the_error_is_in_percent_of_the_predicted_number_and_the_signed_error_keeps_its_sign"

[[claims]]
id = "c2"
text = "summary reports the spread of a predicted observation's error and signed error"
check = "test crates/ledgerbook-cli/tests/cli.rs::summary_gives_the_error_and_the_signed_error_of_predictions"

[[claims]]
id = "c3"
text = "A predicted value of 0 is refused with its own error code"
check = "test crates/ledgerbook-cli/tests/cli.rs::a_prediction_of_zero_is_refused_with_its_own_code"
+++
# ADR 5952: Summary and compare read predictions as errors

## Context

A `predicted` observation holds a predicted number, a measured number and a unit ([ADR bdbx](../1-product/bdbx-ledgerbook-product.md)). It is stored, and `show` prints it, but `summary` and `compare` skip it. A program that predicts a value and measures it, such as a memory estimate checked against the memory a run used, cannot read back how far its predictions are from what was measured, and a criterion such as "within 5% on 10 points" cannot be checked with ledgerbook. The user chose this extension on 2026-12-03.

## Decision

- **A `predicted` value has two errors,** both in percent of the predicted number:
  - **The error** is `|measured − predicted| / |predicted| × 100`. It is never negative, and lower is better.
  - **The signed error** is `(measured − predicted) / |predicted| × 100`. It is positive when the measured number is higher than the predicted one, so it shows whether predictions run low or high. It has no better direction.
- **`summary` of a `predicted` observation** gives, per group, the spread (count, minimum, median, maximum) of the error and the spread of the signed error, as it does for numbers. The maximum error is the number to hold against a limit such as 5%.
- **`compare` of two groups** compares the spreads of their errors, as it does for numbers: the difference of the medians, whether the spreads overlap, and the better side (the lower error) when they do not. It also gives the difference of the medians of the signed errors, which never decides the better side.
- **A predicted value of 0 is refused** with its own error code, because its relative error is not a number. An error that is too large to be a number is refused as out of range, as a difference of numbers is. A group is never summarised with a guess.
- **Units must match** inside a group, as for numbers, and the same error as for numbers is raised when they do not. A group that mixes `predicted` with numbers or flags of the same observation is an error, as mixed kinds are today.
- **The output is part of the interface:** the `--json` output of `summary` and `compare` and the `schema` document show it, the new error code comes from the table of error codes, and the snapshot of the schema is updated.
- **The core owns the rule.** The error and its spread are computed in the `ledgerbook` library crate, and the command only prints them, so another product reading runs through the library gets the same answer.

## Consequences

**Positive**
- A predictor's accuracy is read back with `summary`, and two versions of a predictor are compared with `compare`, with the noise stated.
- No new kind and no change to what is stored.

**Negative**
- A value predicted as 0 cannot be summarised.

## Alternatives considered

- **The signed error alone.** A spread of signed errors has a median near 0 when the errors cancel, so its maximum cannot be held against a limit. It is kept next to the error, not instead of it.
- **The error alone.** It cannot say whether predictions run high or low. Rejected on 2026-12-03, when the owner asked for both.
- **The error in the unit of the observation** (for example gigabytes). It is not comparable between observations, and a limit such as 5% needs a percent. Rejected.
- **Reading the stored runs with a script.** Rejected by the project's tool principle: ledgerbook does measurements.
