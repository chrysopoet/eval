# ledgerbook

The core of the product: what a measurement is, and the rules for recording and comparing runs. It depends on nothing else in ledgerbook. The other components depend on it ([ADR 0002](../../docs/adr/0002-storage-and-layout.md)).

## Contents

| Module | Holds |
|---|---|
| `domain` | `RunData` and `Run`, `Observation`, `Value` (the kinds), `Direction`, `Conditions`, and the validation of a run |
| `store` | The `RunStore` port (`insert`, `get`, `list`), the `Filter`, and `record`, the one way a run enters a store |
| `summary` | `spread`, `compare` and `summarise`: a group's spread, and the comparison of two groups |
| `error` | The errors of each, as variants a caller can match |

## Use as a library

Other products depend on this crate and on the adapters they choose. Every public item is documented, and a lint keeps it so: read the API with `cargo doc -p ledgerbook --open`. The shortest working example, which finds a project's store, runs a spec and reads the results, is the test in [`ledgerbook-consumer`](../ledgerbook-consumer/README.md).

## Rules

- **Kinds:** `number` (a value, a unit, and which way is better), `flag` (pass or fail), `text`, and `predicted` (a predicted and a measured number, with a unit).
- **A run is valid** when its measurement, group, observation names and condition keys are names (1 to 128 characters: ASCII letters, digits, `_`, `-` and `.`), it has at least one observation, no two observations share a name, every number is finite, and no unit is blank. `record` checks this before it stores. A run that fails is never stored.
- **Runs are never overwritten,** and none is deleted one by one.
- **A summary** is made per group, for one observation: the spread (count, minimum, median and maximum) of numbers, or passed out of total for flags. Mixed kinds or units in one group are an error, not a guess.
- **A comparison** of two groups gives the difference of their medians, and says the difference is within the spread when their ranges overlap. It names the better group only when the ranges do not overlap and the observation says which way is better.

## Test

Unit tests sit beside the code. Property tests (`tests/properties.rs`) check the validators and the summaries over generated values, with the extremes a float can hold; one of them found that the median of numbers near the largest float overflowed. Each store is tested against the contract in [`ledgerbook-testkit`](../ledgerbook-testkit/README.md), which includes the limit of a listing.
