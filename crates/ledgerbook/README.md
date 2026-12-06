# ledgerbook

The core of the product: what a measurement is, and the rules for recording and comparing runs. It depends on nothing else in ledgerbook. The other components depend on it ([ADR 0002](../../docs/adr/0002-storage-and-layout.md)).

## Contents

| Module | Holds |
|---|---|
| `domain` | `RunData` and `Run`, `Observation`, `Value` (the kinds), `Direction`, `Conditions`, and the validation of a run |
| `store` | The `RunStore` port (`insert`, `get`, `list`, and `delete`, `tag`, `untag`, `tags_of` of [ADR 0026](../../docs/adr/0026-a-measurement-workflow-without-wrappers.md), and `scan`, which visits the runs `list` would give, one at a time, of [ADR 0027](../../docs/adr/0027-discovery-and-plain-errors.md)), the `Filter` (with `without_tags`), and `record`, the one way a run enters a store |
| `summary` | `spread`, `compare` and `summarise`: a group's spread; `summarise_all`, every observation but text, in the order they first appear ([ADR 0027](../../docs/adr/0027-discovery-and-plain-errors.md)); and `compare_groups`, the comparison of two groups |
| `overview` | `describe`: what the runs that match hold, one `MeasurementOverview` per measurement (runs, first and last time, groups, batches, the last batch, and each observation's kind, unit and direction), read through `scan`; and `check_names`, which tells a wrong measurement or observation from filters that left no run, with the names that exist ([ADR 0027](../../docs/adr/0027-discovery-and-plain-errors.md)) |
| `workflow` | The rules of [ADR 0026](../../docs/adr/0026-a-measurement-workflow-without-wrappers.md): `latest_batch` (what `--batch last` selects), `report` (one row per group, with the percent and the overlap against a baseline), `drift` (whether a group of at least `DRIFT_MIN_NUMBERS`, eight, has earlier and later halves that do not overlap, and how far its median moved, of [ADR 0028](../../docs/adr/0028-drift-needs-enough-runs.md)), `run_order` with `Order` (cells, interleaved, or shuffled by a seed), and `new_batch` (a batch's id and seed, from the time and the caller's entropy) with `utc` (the date and time of an instant), of [ADR 0027](../../docs/adr/0027-discovery-and-plain-errors.md) |
| `unit` | `convert` and `convertible`: the one rule for giving a number in another unit. Memory units (`bytes`, `KiB`, `MiB`, `GiB`) convert by powers of 1,024; other units only to themselves ([ADR 0015](../../docs/adr/0015-service-memory-requests-and-predictions.md)) |
| `error` | The errors of each, as variants a caller can match; `LookupError` carries the names that exist |

## Use as a library

Other products depend on this crate and on the adapters they choose. Every public item is documented, and a lint keeps it so: read the API with `cargo doc -p ledgerbook --open`. The shortest working example, which finds a project's store, runs a spec and reads the results, is the test in [`ledgerbook-consumer`](../ledgerbook-consumer/README.md).

## Rules

- **Kinds:** `number` (a value, a unit, and which way is better), `flag` (pass or fail), `text`, and `predicted` (a predicted and a measured number, with a unit).
- **A run is valid** when its measurement, group, observation names and condition keys are names (1 to 128 characters: ASCII letters, digits, `_`, `-` and `.`), it has at least one observation, no two observations share a name, every number is finite, and no unit is blank. `record` checks this before it stores. A run that fails is never stored.
- **Runs are never overwritten.** A run is removed only by an explicit request (`delete`), and a tag is kept apart from the run, so a run itself never changes ([ADR 0026](../../docs/adr/0026-a-measurement-workflow-without-wrappers.md)).
- **A summary** is made per group, for one observation: the spread (count, minimum, median and maximum) of numbers, passed out of total for flags, or the spread of the error and of the signed error of predictions. `text` is not summarised. `summarise` takes which runs to read, `Runs`: by default (`Runs::Passed`) a run that failed (it has the observation `passed`, and it is false) is left out of every observation but `passed`, and a run with no `passed` observation always counts; `Runs::All` reads every run. A group gives `runs` (all its runs) and `not_passed` (how many were left out); a group whose every run was left out is listed with no figures ([ADR 0018](../../docs/adr/0018-summary-reads-the-runs-that-passed.md)). `compare_groups` compares groups already summarised, so it follows the `Runs` they were made with. Mixed kinds or units in one group are an error, not a guess.
- **The error of a prediction** is `|measured − predicted| / |predicted| × 100`, in percent, and lower is better. The signed error is `(measured − predicted) / |predicted| × 100`: positive when the measured number is higher, and with no better direction. A predicted number of 0 is refused ([ADR 0014](../../docs/adr/0014-summary-of-predicted.md)).
- **A comparison** of two groups gives the difference of their medians, and says the difference is within the spread when their ranges overlap. It names the better group only when the ranges do not overlap and the observation says which way is better. Two groups of predictions are compared by their errors, and the difference of their signed error medians is given next to it. Numbers are not compared with predictions.

## Test

Unit tests sit beside the code. Property tests (`tests/properties.rs`) check the validators and the summaries over generated values, with the extremes a float can hold; one of them found that the median of numbers near the largest float overflowed. Each store is tested against the contract in [`ledgerbook-testkit`](../ledgerbook-testkit/README.md), which includes the limit of a listing.
