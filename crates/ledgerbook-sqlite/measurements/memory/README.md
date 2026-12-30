# SQLite read memory

Run from the repository root in an isolated scratch workspace. Reserve
256 MiB of free memory and 100 MiB of fixture storage in addition to
normal build requirements. Set `LEDGERBOOK_FIXTURE` to an empty private
scratch directory. Use the project archive for `LEDGERBOOK_DB`. The two
paths must be separate. No live model or external service is involved.

```sh
cargo build --offline --locked --release -p ledgerbook-sqlite --example run_memory
bin=target/release/examples/run_memory
"$bin" seed
"$bin" 1000
```

Check that `"$bin" 20001` fails on the row count before measuring. The
fixture holds 20000 records with one short condition, one number, one
flag and one short text, without a raw input. Each read checks the count,
order and observation count. The 1000-row limit matches the CLI default.
Run seven trials per limit after one warmup, with no competing builds.

```sh
folder=crates/ledgerbook-sqlite/measurements/memory
ledgerbook spec check "$folder/list.toml"
ledgerbook spec run "$folder/list.toml"
ledgerbook summary --measurement ledgerbook-small-run-memory --batch last --require-completed
```

Compare median peak RSS across limits. The difference divided by the
additional records estimates the incremental process cost, including
SQLite cache and allocator effects. This excludes CLI rendering. Keep
the fixture only while readers need it.

On Apple silicon, batch `20261227T042520-6858` completed all 28 reads at
`e8c8368`. Median peak RSS for 1, 1000, 10000 and 20000 rows was 3.344,
5.000, 19.156 and 31.156 MiB respectively. The last 10000 records added
12 MiB, about 1.23 KiB per record. These figures support keeping the
bounded list unchanged. They do not predict costs for long payloads.

Scope the database override to measurement commands. To test CLI
isolation, run its tests with `LEDGERBOOK_DB` pointing to an absent
file in disposable scratch and check that the file remains absent.

## Summary memory

Use the same seeded store and resource budget. Run `"$bin" list` and
`"$bin" scan` first. Both require one group with 20000 observations,
minimum 0, median 9999.5 and maximum 19999. The first loads all rows
before summarising. The second uses the visitor with `SummaryScan`.
Both retain exact numeric values. Require seven successful trials per
method and compare peak RSS. An invalid mode must fail.

```sh
ledgerbook spec check "$folder/summary.toml"
ledgerbook spec run "$folder/summary.toml"
ledgerbook summary --measurement ledgerbook-summary-memory --batch last --require-completed
```

Batch `20261227T042753-711a` used an exploratory scan limited to numeric
costs on this all-completed fixture. It informed the implementation.
Use the comparison of the two library paths for the shipped behavior.

## Condition filters

With the same budget, build the release example and use `"$bin" filter-seed`
once in fresh scratch. The separate filter database has 20000 records
with two conditions. Check `"$bin" filter-store rare` and
`"$bin" filter-rust all`. An unknown selectivity must fail. Run
`ledgerbook spec check "$folder/filter.toml"` then
`ledgerbook spec run "$folder/filter.toml"`. Check all 28 runs with
`ledgerbook summary --measurement ledgerbook-condition-filter --batch last --require-completed`.
Each trial checks every returned timestamp and the count. One condition
matches 1% and the other matches every row. The control checks the same
conditions in the caller after decoding.

Batch `20261227T043330-1b11` found little difference between the original
adapter and the caller. A SQL JSON lookup in `20261227T043356-4dcb`
helped selective queries but repeated parsing on full matches. The
adapter now checks all conditions before decoding observations. This
still reads the candidate rows. It cannot catch damaged observations
in excluded records. Use a full read to check the whole store.

## Query pushdown

With the same 20000-row seeded fixture (40 batches of 500 rows), check
`"$bin" batch-last`, `"$bin" gated-summary`, `"$bin" list-tags`, and
`"$bin" scan`, then run `ledgerbook spec check "$folder/queries.toml"`
and `ledgerbook spec run "$folder/queries.toml"`.

Batch `20261230T162732-300c` completed all 28 reads. Median wall time
and peak RSS were: `batch-last` 12.66 ms / 6.72 MiB, `gated-summary`
37.76 ms / 6.16 MiB (matching streaming `scan` at 38.51 ms / 6.16 MiB),
and `list-tags` 42.50 ms / 31.64 MiB (single bulk tag lookup after
loading all 20000 rows).
