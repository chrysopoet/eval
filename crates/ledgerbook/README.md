# ledgerbook

## Read-only development queries

For a numeric phase, call `phases::join` with separate frozen and observed
records from one measurement. Each input must have a development split,
workload, calibration, configuration and attempt. The caller supplies the
exact unit. Observation names identify phases. A missing record and a record
without that observation are distinct. A failed trial keeps any values
recorded before failure. The [fixture](../ledgerbook-consumer/tests/phases.rs)
exercises refusals. Timestamps establish order only when the clock is trusted.
Use an immutable snapshot for predictions. This query cannot prove that
the caller froze them before seeing the results.

Pass a caller-approved slice of validated records to `development::query`.
Keep sealed tasks and private conditions outside the catalog. Only a
matching measurement marked `split=development` is visible. Vary the
interface through the group and keep every condition fixed. The returned
attempts show incompatible limits, absent observations and recorded
completion and timeout flags. Use `completed` for all attempts and query
the desired metric separately for completed runs. Supply `completed=false`
for a timeout. Missing flags stay unknown. The caller must enforce access
before querying.

The [consumer fixture](../ledgerbook-consumer/tests/development.rs)
checks summary and comparison parity against the direct library calls.

## Compare pass rates

For independent flag groups, `compare` prints a 95% Newcombe interval for
the difference in percentage points (B minus A). With 10 of 10 passes in A
and 2 of 10 in B the observed difference is −80 points and the interval
is −94.332 to −38.404. Repeated attempts on the same case can violate
independence. Use the existing Fisher test for the command's verdict.

The library exposes `ledgerbook::summary::difference_interval`. The JSON
contract stays unchanged. The [reference cases](../ledgerbook-consumer/tests/interval.rs)
use the [independent Newcombe method](https://www.statsmodels.org/stable/generated/statsmodels.stats.proportion.confint_proportions_2indep.html)
with Wilson limits and no continuity correction.

## Core concepts

The core of the product: what a measurement is, and the rules for recording and comparing runs. It depends on nothing else in ledgerbook. The other components depend on it ([ADR bdbx](../../docs/adr/2026-12-03-095415-bdbx-ledgerbook-product.md)).

## Contents

| Module | Holds |
|---|---|
| `domain` | `RunData` and `Run`, `Observation`, `Value` (the kinds), `Direction`, `Conditions`, and the validation of a run |
| `store` | The `RunStore` port (`insert`, `get`, `list`, and `delete`, `tag`, `untag`, `tags_of`, and `scan`, which visits the runs `list` would give, one at a time, of [ADR yufv](../../docs/adr/2026-12-06-150927-yufv-measurement-workflow-and-discovery.md)), the `Filter` (with `without_tags`), and `record`, the one way a run enters a store |
| `summary` | `spread`, `compare` and `summarise`: a group's spread; `summarise_all`, every observation, in the order they first appear ([ADR yufv](../../docs/adr/2026-12-06-150927-yufv-measurement-workflow-and-discovery.md), [ADR j3at](../../docs/adr/2026-12-03-153149-j3at-summary-and-compare.md)); and `compare_groups`, the comparison of two groups, with `fisher_exact` and `compare_flags` for flags, `check_comparable`, which refuses an observation that is only text; `check_completed` and `check_one_value`, whether every run read completed and gave one value of an observation; `count_completed`, how many runs completed and did not; and `check_median_at_most` and `not_worse_within`, a bound on each group's median and a tolerance for a group not worse than another ([ADR 2etn](../../docs/adr/2026-12-14-131540-2etn-checks-with-a-bound-a-median-at-most-a-number-and-a-toleranc.md)) |
| `overview` | `describe`: what the runs that match hold, one `MeasurementOverview` per measurement (runs, first and last time, groups, batches, the last batch, and each observation's kind, unit and direction), read through `scan`; and `check_names`, which tells a wrong measurement or observation from filters that left no run, with the names that exist ([ADR yufv](../../docs/adr/2026-12-06-150927-yufv-measurement-workflow-and-discovery.md)) |
| `workflow` | The rules of [ADR yufv](../../docs/adr/2026-12-06-150927-yufv-measurement-workflow-and-discovery.md): `latest_batch` (what `--batch last` selects), `report` (one row per group, with the percent and the noise verdict against a baseline), `drift` (whether a group of at least `DRIFT_MIN_NUMBERS`, eight, has earlier and later halves that differ beyond the noise, and how far its median moved), `run_order` with `Order` (cells, interleaved, or shuffled by a seed), and `new_batch` (a batch's id and seed, from the time and the caller's entropy) with `utc` (the date and time of an instant) |
| `unit` | `convert` and `convertible`: the one rule for giving a number in another unit. Memory units (`bytes`, `KiB`, `MiB`, `GiB`) convert by powers of 1,024; other units only to themselves ([ADR 23x5](../../docs/adr/2026-12-03-153149-23x5-services-observers-and-predictions.md)) |
| `error` | The errors of each, as variants a caller can match; `LookupError` carries the names that exist |

## Use as a library

Other products depend on this crate and on the adapters they choose. Every public item is documented, and a lint keeps it so: read the API with `cargo doc -p ledgerbook --open`. The shortest working example, which finds a project's store, runs a spec and reads the results, is the test in [`ledgerbook-consumer`](../ledgerbook-consumer/README.md).

## Rules

- **Kinds:** `number` (a value, a unit, and which way is better), `flag` (pass or fail), `text`, and `predicted` (a predicted and a measured number, with a unit).
- **A run is valid** when its measurement, group, observation names and condition keys are names (1 to 128 characters: ASCII letters, digits, `_`, `-` and `.`), it has at least one observation, no two observations share a name, every number is finite, and no unit is blank. `record` checks this before it stores. A run that fails is never stored.
- **Runs are never overwritten.** A run is removed only by an explicit request (`delete`), and a tag is kept apart from the run, so a run itself never changes ([ADR yufv](../../docs/adr/2026-12-06-150927-yufv-measurement-workflow-and-discovery.md)).
- **A summary** is made per group, for one observation: the spread (count, minimum, median and maximum) of numbers, true out of total for flags, the spread of the error and of the signed error of predictions, or for `text` every distinct value with its count, the largest first, then by value (`TextSummary`, [ADR j3at](../../docs/adr/2026-12-03-153149-j3at-summary-and-compare.md)). `summarise` takes which runs to read, `Runs`: by default (`Runs::Completed`) a run that failed (it has the observation `completed`, and it is false) is left out of every observation but `completed`, and a run with no `completed` observation always counts; `Runs::All` reads every run. A group gives `runs` (all its runs) and `not_completed` (how many were left out); a group whose every run was left out is listed with no figures. `compare_groups` compares groups already summarised, so it follows the `Runs` they were made with. Mixed kinds or units in one group are an error, not a guess.
- **The error of a prediction** is `|measured − predicted| / |predicted| × 100`, in percent, and lower is better. The signed error is `(measured − predicted) / |predicted| × 100`: positive when the measured number is higher, and with no better direction. A predicted number of 0 is refused ([ADR j3at](../../docs/adr/2026-12-03-153149-j3at-summary-and-compare.md)).
- **A comparison** of two groups gives the difference of their medians, and the p-value of the Mann-Whitney rank test (`rank_test`, two-sided, exact up to 50 numbers against 50 and a normal approximation beyond). The difference is within the noise when p is above 0.05 (`SIGNIFICANCE`) and the ranges overlap: the ranges alone decide for groups too small for p to reach 0.05, such as three numbers each. It names the better group only when the difference is not within the noise and the observation says which way is better. Two groups of predictions are compared by their errors, and the difference of their signed error medians is given next to it. Numbers are not compared with predictions. Two groups of flags are compared by their counts: the share of true in each, the difference in percentage points, and the p-value of Fisher's exact test, two-sided, which takes each run as independent; it names the group with the larger share when p is at most 0.05 (`SIGNIFICANCE`), and otherwise the difference is within the noise. Groups of different kinds are `MixedKinds`, a group with no figures `NoFigures`, and an observation that is only text `NotNumeric` ([ADR dz8c](../../docs/adr/2026-12-03-153149-dz8c-spec-and-runner.md)).

## Test

Unit tests sit beside the code. Property tests (`tests/properties.rs`) check the validators and the summaries over generated values, with the extremes a float can hold; one of them found that the median of numbers near the largest float overflowed. Each store is tested against the contract in [`ledgerbook-testkit`](../ledgerbook-testkit/README.md), which includes the limit of a listing.
