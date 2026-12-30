# State: src

Stage: incubating.

## Goals
- `chrysopoet/ledgerbook/harden-ledgerbook`: Harden Ledgerbook reliability, efficiency, structure, and ergonomics (0/14 gates)

## Architecture
- `chrysopoet/ledgerbook/bdbx` [product]: ledgerbook: a product for measurements — ### The product
- `chrysopoet/ledgerbook/tgwx` [data]: The store lives in a workroom workspace, and nothing secret is recorded — ### Workspaces are workroom's
- `chrysopoet/ledgerbook/23x5` [design]: Observers, services and predictions: what the runner measures beside a command — ### Programs start through sequester
- `chrysopoet/ledgerbook/dz8c` [interfaces]: Spec and runner: a TOML grid of commands, and how their output is read — ### `ledgerbook run`: one command, one run
- `chrysopoet/ledgerbook/j3at` [interfaces]: Summary and compare: bounded lists, runs that completed, and every kind of value — ### Lists are bounded
- `chrysopoet/ledgerbook/yufv` [interfaces]: A measurement workflow without wrappers: steps, batches, reports and discovery — ### Untimed steps: `setup`, `prepare`, `cleanup`
- `chrysopoet/ledgerbook/2etn` [interfaces]: Checks with a bound: a median at most a number, and a tolerance for not worse — **`summary --require-median-at-most OBSERVATION=NUMBER[UNIT]`.** Exit 3 unless at least one group read has numbers of the observation, and the median of every such group is at m...
- `chrysopoet/ledgerbook/3e7w` [interfaces]: pair the runs of two groups by a condition — **`compare --pair-by KEY`**, for numbers only. The runs of group `a` and group `b` are paired by the value of the condition `KEY`: for each value, the median of a's runs and the...
- `chrysopoet/ledgerbook/uehp` [interfaces]: spec run and spec check take --cell to run or check named cells — **`spec run FILE --cell NAME`** runs only the named cells, each with its whole grid of warm-up and recorded runs. `--cell` is repeatable. The cells run in the spec's `order`, am...
- `chrysopoet/ledgerbook/q367` [data]: Reconcile numeric stream observations by model step — Accept numeric stream events in the core. Give each generation a dense ordinal within its attempt. Count the first nonempty fragment including
- `chrysopoet/ledgerbook/zptg` [quality]: Quantify uncertainty in the difference between two pass rates — Report the 95% independent Newcombe interval for B minus A in percentage points. Combine opposing Wilson score distances by quadrature without continuity correction. The library...
- `chrysopoet/ledgerbook/fd5h` [quality]: Harden Ledgerbook reliability, efficiency, structure, and ergonomics — Keep the single-file, serverless SQLite architecture (ADR `bdbx`) and `0o600` workspace privacy model (ADR `tgwx`), and execute hardening in ordered, verified stages:

## Plan
- Ready: chrysopoet/ledgerbook/sqlite-concurrency-and-permissions, chrysopoet/ledgerbook/runner-service-and-spec-correctness, chrysopoet/ledgerbook/http-client-timing-and-streaming, chrysopoet/ledgerbook/background-jobs-reliability, chrysopoet/ledgerbook/stats-correctness-and-hot-paths, chrysopoet/ledgerbook/agent-schema-and-diagnostics, chrysopoet/ledgerbook/cli-ergonomics-and-output-hygiene, chrysopoet/ledgerbook/dev-deps-ci-and-test-hygiene, chrysopoet/ledgerbook/restructure-core-and-sqlite-types, chrysopoet/ledgerbook/restructure-spec-and-runner-modules, chrysopoet/ledgerbook/restructure-cli-dispatch-render-and-tests
- Blocked: chrysopoet/ledgerbook/sqlite-indexes-and-query-pushdown, chrysopoet/ledgerbook/query-bounds-snapshots-and-scan-diagnostics, chrysopoet/ledgerbook/sqlite-schema-v3-restructure-and-migration

## Open Questions
- Q2, Q3, Q5, Q6, Q7, Q8

