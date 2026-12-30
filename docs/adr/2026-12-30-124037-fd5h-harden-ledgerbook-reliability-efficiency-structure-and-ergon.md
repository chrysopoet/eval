# ADR chrysopoet/ledgerbook/fd5h: Harden Ledgerbook reliability, efficiency, structure, and ergonomics

## Context

Ledgerbook is the single-file measurement store and runner used across Chrysopoet. An audit of all ten workspace crates found concrete reliability hazards (SQLite lock contention and open-time writes, runner service/setup/lines/gate bugs, background job handoff and flush races, statistical edge cases), avoidable performance bottlenecks (unindexed SQLite scans, N+1 tag queries, HTTP client setup inside timed windows, O(N^2) and multi-pass statistics, heavy offline dev-dependencies), agent/human usability friction (schema drift, first-error-only spec validation, single-valued summary gates, raw Debug/JSON text leakage), and monolithic source files that obscure ownership boundaries.

Rather than adding speculative features or replacing SQLite with a server or custom multi-file LSM engine, this decision establishes one measurable hardening goal covering storage, runner, statistics, CLI ergonomics, and internal module boundaries.

## Decision

Keep the single-file, serverless SQLite architecture (ADR `bdbx`) and `0o600` workspace privacy model (ADR `tgwx`), and execute hardening in ordered, verified stages:

1. **SQLite v2 concurrency, indexing, and operational guardrails first.** Configure WAL, `busy_timeout`, no-op open checks, atomic `0o600` file creation, dynamic measurement/batch/tag indexes, SQL `--batch last` resolution, batched tag queries, single-transaction read snapshots on `inspect()`, explicit scan/memory bounds, and scan diagnostics.
2. **Measurement-gated SQLite schema v3 restructuring.** After v2 indexing lands, benchmark 20k-200k-run workloads (with and without bulky `raw` payloads) under `crates/ledgerbook-sqlite/measurements/memory`. If measurements justify migration, restructure into narrow source tables (`condition_sets`, `runs` with promoted `batch_id` and `failed`, sparse `run_raw`, `WITHOUT ROWID` `tags` and `reserved_batches`) plus atomically maintained, rebuildable derived tables (`condition_entries` inverted index and `batches` summary table) via one built-in transactional `v2 -> v3` upgrade (`BEGIN IMMEDIATE ... COMMIT`), an explicit `ledgerbook migrate` command (`--dry-run` and `0o600` backup snapshot), and disposable recovery tests, without keeping permanent parallel v2 query paths.
3. **Runner, HTTP, background-job, and statistics correctness.** Fix setup/service/lines/copy-gate/digest bugs, reuse `ureq::Agent` outside timed windows with streaming body drains, close job handoff/flush/entropy/tail/listing races, fix mixed-unit/NaN/overflow statistical edge cases, and optimize report, summary, rank, and pairing hot paths.
4. **Agent schema accuracy, CLI ergonomics, and lean dev/CI checks.** Reconcile `ledgerbook schema` with behavior, collect multi-error spec validation diagnostics with field paths, surface readiness probe errors and service stderr, fix `parse_bound` and `compare --group`, make summary filters repeatable, clean up text/Markdown output parity, strip unused `jsonschema` network features, align CI with Cargo resolution, and eliminate temp-file test leaks.
5. **Internal crate restructuring.** Split oversized core analytics, spec, runner, and CLI files into focused modules, centralize `Run::is_failed()` and `Run::group_key()`, separate read-only vs writable SQLite store handles at compile time, and split monolithic CLI integration tests without breaking the public API or crate dependency rules.

## Consequences

Each hardening area is gated by an explicit claim (`c1`-`c14`) and delivered by a dedicated `next` plan item. Existing SQLite v2 data is preserved losslessly through any schema v3 migration, while derived tables remain rebuildable from authoritative runs. No server process, external migration script, or new product scope is introduced.
