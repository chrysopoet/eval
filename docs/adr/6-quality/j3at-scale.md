+++
id = "j3at"
title = "Scale: bounded lists, summaries of matching runs"
date = 2026-12-03
needs = ["bdbx", "jxhm"]
amends = []
supersedes = []

[[claims]]
id = "c1"
text = "list shows the newest 1,000 runs by default and says what it left out"
check = "test crates/ledgerbook-cli/tests/cli.rs::list_shows_the_newest_1000_by_default_and_says_what_it_left_out"

[[claims]]
id = "c2"
text = "The store returns no more runs than the limit"
check = "test crates/ledgerbook-cli/tests/cli.rs::the_store_itself_holds_no_more_than_the_limit"
+++
# ADR j3at: Scale: bounded lists, summaries of matching runs

## Context

Principle 1 says to measure before optimizing, and principle 4 says to avoid queries over data that grows without bound. The store only grows: a run is never overwritten or deleted one by one ([ADR jxhm](../4-data/jxhm-storage-and-layout.md)). `list` read every matching run into memory before it printed any.

The reading commands were measured with ledgerbook itself: a spec whose grid was the command and the number of runs in the store, five runs of each cell after one warm-up, in a release build, on an Apple M5 Pro with 24 GB, on 2026-12-03. The stores were generated: 10 measurements of 50 groups, each run with three observations. `wall_time` and `peak_memory` are the observations the runner records. The medians:

| Runs in the store | `summary` or `compare` of one measurement | `list` of one measurement | `list` of every run |
|---|---|---|---|
| 1,000 | 25 ms, 9 MiB | 25 ms, 10 MiB | 32 ms, 18 MiB |
| 10,000 | 32 ms, 12 MiB | 37 ms, 20 MiB | 82 ms, 103 MiB |
| 100,000 | 57 ms, 26 MiB | 92 ms, 103 MiB | 544 ms, 934 MiB |
| 500,000 | 155 ms, 80 MiB | 327 ms, 472 MiB | 2,866 ms, 4,183 MiB |

`show` takes about 25 ms at any size, which is mostly the start of the process. A measurement is a tenth of the store here, so `summary` read 50,000 runs in the last row.

## Decision

- **`list` shows the newest 1,000 runs that match, unless told otherwise.** `--limit N` changes the number, and `--all` lists every match. The runs shown are in time order, oldest first, as before.
- **A cut is never silent.** When runs are left out, the standard error says so, and with `--json` the output has `truncated: true`. `truncated` is in every listing, false when nothing was left out.
- **The limit is the store's.** The `Filter` of the store port has a `limit`: the newest runs that match. A store reads no more runs than it returns, so the limit bounds the memory, which a cut made by the caller would not.
- **`summary` and `compare` read every run that matches.** An exact spread needs every value, and the measured cost is linear in the runs that match: 155 ms and 80 MiB for 50,000. They are not bounded, and they are not changed until a measurement shows a cost that matters.
- **`--all` is not bounded.** Its help says that all the runs are held in memory.

After the change the default `list` took 38 ms and 18 MiB at 10,000, 100,000 and 500,000 runs. `--all` was unchanged: 538 ms and 934 MiB at 100,000, and 2,892 ms and 4,306 MiB at 500,000.

## Consequences

**Positive**
- `list` costs the same however large the store grows.
- The memory of a listing is bounded unless `--all` asks for everything.

**Negative**
- A script that reads `list --json` and expects every run now gets 1,000. It must read `truncated`, or pass `--all`.
- `--all` on a large store can use gigabytes. A run held in memory takes about 8.5 KB.

## Alternatives considered

- **Stream the output.** No limit and flat memory, but it changes the store port and the output code, and a failure in the middle of the output leaves a half-written result, which needs its own rule. Rejected for now.
- **Leave it, and document the cost.** Nothing changes in behavior, but the unbounded query stays. Rejected.
- **A limit made by the caller after the store has read every run.** Bounds the output but not the memory, which was the problem. Rejected.
