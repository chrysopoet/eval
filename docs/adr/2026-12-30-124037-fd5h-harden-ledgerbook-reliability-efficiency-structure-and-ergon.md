+++
id = "chrysopoet/ledgerbook/fd5h"
area = "quality"
needs = ["chrysopoet/ledgerbook/bdbx", "chrysopoet/ledgerbook/tgwx", "chrysopoet/ledgerbook/23x5", "chrysopoet/ledgerbook/dz8c", "chrysopoet/ledgerbook/j3at", "chrysopoet/ledgerbook/yufv"]

[[claim]]
id = "c1"
text = "SQLite open() and inspect() succeed under concurrent read/write contention without SQLITE_BUSY, skip write transactions on up-to-date stores, create Unix store files atomically with mode 0o600, and reject corrupt user_version and invalid tags."

[[claim]]
id = "c2"
text = "EXPLAIN QUERY PLAN confirms index-backed measurement, group, batch, and without-tag queries, list avoids N+1 tag queries, and memory/latency benchmarks improve on --batch last, gated summary, and list --all."

[[claim]]
id = "c3"
text = "Multi-query inspect() commands execute inside one consistent read-snapshot transaction, oversized scans enforce explicit row/memory bounds with actionable hints, and text/JSON diagnostics surface scanned, matched, and truncation counts."

[[claim]]
id = "c4"
text = "After post-v2 benchmarks justify migration, SQLite schema v3 separates condition_sets, narrow runs with promoted batch_id and failed, sparse run_raw, WITHOUT ROWID tags/reserved_batches, and rebuildable derived condition_entries and batches tables via one tested transactional v2->v3 upgrade and explicit ledgerbook migrate workflow."

[[claim]]
id = "c5"
text = "Runner handles setup with parameterized [env], cell-lifetime service failure and mid-cell crash across standard and output=\"lines\" runs, invalid command JSON as completed=false without aborting the batch, streaming digests, two-phase copy rendezvous, interrupt cleanup, and bounded LineReader parsing."

[[claim]]
id = "c6"
text = "ledgerbook-http reuses ureq::Agent outside timed windows, stream-drains >10 MiB response bodies in constant memory, preserves io::ErrorKind, configures redirects explicitly, and honors interrupt cancellation."

[[claim]]
id = "c7"
text = "Background jobs enforce launch->live->done lock ordering, flush logs before .done, clean up failed or timed-out launches, create private 0o600 files, avoid sub-ms batch collisions, handle multibyte UTF-8 in tail, and bound jobs::list I/O to O(limit)."

[[claim]]
id = "c8"
text = "Statistical comparisons refuse mixed units and NaN/zero/overflow edge cases, reconcile expected==0 steps strictly, and match exact numerical results while eliminating multi-pass and quadratic hot paths in report, summary, rank, and pairing."

[[claim]]
id = "c9"
text = "ledgerbook schema and input_schema match CLI behavior, spec validation reports all errors with field paths and valid choices, bring_up surfaces probe errors and service stderr, and typed error codes carry actionable recovery hints."

[[claim]]
id = "c10"
text = "CLI parse_bound supports real unit strings and rejects malformed prefixes, compare omits --group, summary accepts repeatable --require-median-at-most and --group, record validates before creating a store, and human/Markdown/JSON outputs avoid raw Debug/JSON leakage and duplicate rendering."

[[claim]]
id = "c11"
text = "Offline schema dev-dependencies exclude network stacks (reqwest/tokio/hyper/ring), CI matches Cargo.toml resolution with build caching, workflow permutation tests avoid 8! enumeration, and tests leave no temp files behind."

[[claim]]
id = "c12"
text = "Core analytics modules are split cleanly with centralized Run::is_failed() and Run::group_key(), read-only vs writable SQLite store types are enforced at compile time, and workroom lookup uses one side-effect-free helper."

[[claim]]
id = "c13"
text = "ledgerbook-spec and ledgerbook-runner are decomposed into stage-oriented modules with a single shared order execution core and single source of truth for schema/validation constants while preserving public APIs and crate boundaries."

[[claim]]
id = "c14"
text = "ledgerbook-cli splits command dispatch, lazy text/JSON/Markdown renderers, derived schema tables, and per-command integration tests while preserving all CLI, schema, and architecture contracts."
+++
# Harden Ledgerbook reliability, efficiency, structure, and ergonomics

## Context

Ledgerbook is the single-file measurement store and runner used across Chrysopoet. An audit of all ten workspace crates found concrete reliability hazards (SQLite lock contention and open-time writes, runner service/setup/lines/gate bugs, background job handoff and flush races, statistical edge cases), avoidable performance bottlenecks (unindexed SQLite scans, N+1 tag queries, HTTP client setup inside timed windows, O(N^2) and multi-pass statistics, heavy offline dev-dependencies), agent/human usability friction (schema drift, first-error-only spec validation, single-valued summary gates, raw Debug/JSON text leakage), and monolithic source files that obscure ownership boundaries.

Rather than adding speculative features or replacing SQLite with a server or custom multi-file LSM engine, this decision establishes one measurable hardening goal covering storage, runner, statistics, CLI ergonomics, and internal module boundaries.

## Current State

Keep the single-file, serverless SQLite architecture (ADR `bdbx`) and `0o600` workspace privacy model (ADR `tgwx`), and execute hardening in ordered, verified stages:

1. **SQLite v2 concurrency, indexing, and operational guardrails first.** Configure WAL, `busy_timeout`, no-op open checks, atomic `0o600` file creation, dynamic measurement/batch/tag indexes, SQL `--batch last` resolution, batched tag queries, single-transaction read snapshots on `inspect()`, explicit scan/memory bounds, and scan diagnostics.
2. **Measurement-gated SQLite schema v3 restructuring.** After v2 indexing lands, benchmark 20k-200k-run workloads (with and without bulky `raw` payloads) under `crates/ledgerbook-sqlite/measurements/memory`. If measurements justify migration, restructure into narrow source tables (`condition_sets`, `runs` with promoted `batch_id` and `failed`, sparse `run_raw`, `WITHOUT ROWID` `tags` and `reserved_batches`) plus atomically maintained, rebuildable derived tables (`condition_entries` inverted index and `batches` summary table) via one built-in transactional `v2 -> v3` upgrade (`BEGIN IMMEDIATE ... COMMIT`), an explicit `ledgerbook migrate` command (`--dry-run` and `0o600` backup snapshot), and disposable recovery tests, without keeping permanent parallel v2 query paths.
3. **Runner, HTTP, background-job, and statistics correctness.** Fix setup/service/lines/copy-gate/digest bugs, reuse `ureq::Agent` outside timed windows with streaming body drains, close job handoff/flush/entropy/tail/listing races, fix mixed-unit/NaN/overflow statistical edge cases, and optimize report, summary, rank, and pairing hot paths.
4. **Agent schema accuracy, CLI ergonomics, and lean dev/CI checks.** Reconcile `ledgerbook schema` with behavior, collect multi-error spec validation diagnostics with field paths, surface readiness probe errors and service stderr, fix `parse_bound` and `compare --group`, make summary filters repeatable, clean up text/Markdown output parity, strip unused `jsonschema` network features, align CI with Cargo resolution, and eliminate temp-file test leaks.
5. **Internal crate restructuring.** Split oversized core analytics, spec, runner, and CLI files into focused modules, centralize `Run::is_failed()` and `Run::group_key()`, separate read-only vs writable SQLite store handles at compile time, and split monolithic CLI integration tests without breaking the public API or crate dependency rules.

## Consequences

Each hardening area is gated by an explicit claim (`c1`-`c14`) and delivered by a dedicated `next` plan item. Existing SQLite v2 data is preserved losslessly through any schema v3 migration, while derived tables remain rebuildable from authoritative runs. No server process, external migration script, or new product scope is introduced.
