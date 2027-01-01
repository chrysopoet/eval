+++
id = "chrysopoet/eval/hardening"
area = "quality"
needs = ["chrysopoet/eval/store-and-workspaces", "chrysopoet/eval/observers-and-services", "chrysopoet/eval/spec-and-runner", "chrysopoet/eval/summary-and-compare", "chrysopoet/eval/measurement-workflow"]

[[claim]]
id = "c1"
text = "SQLite open() and inspect() succeed under concurrent read/write contention without SQLITE_BUSY, skip write transactions on up-to-date stores, create Unix store files atomically with mode 0o600, and reject corrupt user_version and invalid tags."
check = "test crates/poet-eval-sqlite/src/tests.rs::concurrent_inspect_readers_and_writers_succeed_without_busy"

[[claim]]
id = "c2"
text = "EXPLAIN QUERY PLAN confirms index-backed measurement, group, batch, and without-tag queries, list avoids N+1 tag queries, and memory/latency benchmarks improve on --batch last, gated summary, and list --all."
check = "test crates/poet-eval-sqlite/src/tests.rs::tags_of_many_and_delete_cascade_behave_accurately"

[[claim]]
id = "c3"
text = "Multi-query inspect() commands execute inside one consistent read-snapshot transaction, oversized scans enforce explicit row/memory bounds with actionable hints, and text/JSON diagnostics surface scanned, matched, and truncation counts."
check = "test crates/poet-eval-sqlite/src/tests.rs::inspect_pins_consistent_read_snapshot_under_concurrent_writes"

[[claim]]
id = "c4"
text = "After post-v2 benchmarks justify migration, SQLite schema v3 separates condition_sets, narrow runs with promoted batch_id and failed, sparse run_raw, WITHOUT ROWID tags/reserved_batches, and rebuildable derived condition_entries and batches tables via one tested transactional v2->v3 upgrade and explicit poet-eval migrate workflow."
check = "test crates/poet-eval-sqlite/src/tests.rs::v2_to_v3_migration_preserves_ids_sequence_raw_tags_batches_and_creates_0o600_backup"

[[claim]]
id = "c5"
text = "Runner handles setup with parameterized [env], cell-lifetime service failure and mid-cell crash across standard and output=\"lines\" runs, invalid command JSON as completed=false without aborting the batch, streaming digests, two-phase copy rendezvous, interrupt cleanup, and bounded LineReader parsing."
check = "test crates/poet-eval-runner/tests/runner/workflow_lines.rs::cell_service_failure_and_mid_cell_crash_work_with_output_lines"

[[claim]]
id = "c6"
text = "poet-eval-http reuses ureq::Agent outside timed windows, stream-drains >10 MiB response bodies in constant memory, preserves io::ErrorKind, configures redirects explicitly, and honors interrupt cancellation."
check = "test crates/poet-eval-http/src/lib.rs::a_response_body_larger_than_ten_mib_drains_without_error"

[[claim]]
id = "c7"
text = "Background jobs enforce launch->live->done lock ordering, flush logs before .done, clean up failed or timed-out launches, create private 0o600 files, avoid sub-ms batch collisions, handle multibyte UTF-8 in tail, and bound jobs::list I/O to O(limit)."
check = "test crates/poet-eval-cli/src/jobs.rs::failed_and_timed_out_launches_leave_no_phantom_job_records"

[[claim]]
id = "c8"
text = "Statistical comparisons refuse mixed units and NaN/zero/overflow edge cases, reconcile expected==0 steps strictly, and match exact numerical results while eliminating multi-pass and quadratic hot paths in report, summary, rank, and pairing."
check = "test crates/poet-eval/src/summary/stats/tests.rs::optimized_rank_test_matches_reference_dp_with_and_without_ties"

[[claim]]
id = "c9"
text = "poet-eval schema and input_schema match CLI behavior, spec validation reports all errors with field paths and valid choices, bring_up surfaces probe errors and service stderr, and typed error codes carry actionable recovery hints."
check = "test crates/poet-eval-cli/tests/spec.rs::spec_check_and_run_and_paired_compare_surface_structured_diagnostics_and_recovery"

[[claim]]
id = "c10"
text = "CLI parse_bound supports real unit strings and rejects malformed prefixes, compare omits --group, summary accepts repeatable --require-median-at-most and --group, record validates before creating a store, and human/Markdown/JSON outputs avoid raw Debug/JSON leakage and duplicate rendering."
check = "test crates/poet-eval-cli/tests/summary.rs::summary_supports_repeatable_group_and_repeatable_require_median_at_most"

[[claim]]
id = "c11"
text = "Offline schema dev-dependencies exclude network stacks (reqwest/tokio/hyper/ring), CI matches Cargo.toml resolution with build caching, workflow permutation tests avoid 8! enumeration, and tests leave no temp files behind."
check = "test crates/poet-eval/src/workflow.rs::unchanged_runs_are_flagged_by_chance_in_2_of_70_orders_at_eight"

[[claim]]
id = "c12"
text = "Core analytics modules are split cleanly with centralized Run::is_failed() and Run::group_key(), read-only vs writable SQLite store types are enforced at compile time, and poet-workspace lookup uses one side-effect-free helper."
check = "test crates/poet-eval-cli/tests/architecture.rs::every_poet_eval_crate_depends_only_on_its_allowed_crates"

[[claim]]
id = "c13"
text = "poet-eval-spec and poet-eval-runner are decomposed into stage-oriented modules with a single shared order execution core and single source of truth for schema/validation constants while preserving public APIs and crate boundaries."
check = "test crates/poet-eval-runner/tests/runner/workflow_lines.rs::setup_receives_only_fixed_env_when_other_env_entries_are_parameterized"

[[claim]]
id = "c14"
text = "poet-eval-cli splits command dispatch, lazy text/JSON/Markdown renderers, derived schema tables, and per-command integration tests while preserving all CLI, schema, and architecture contracts."
check = "test crates/poet-eval-cli/src/render/mod.rs::answers_carry_only_the_requested_representation"

[[claim]]
id = "c15"
text = "poet-eval::timing verifies serialized monotonic timers fail-closed on clock inversions or unserialized under-measurement, records compiler/layout metadata as schema-compatible condition pairs, and rejects small speedups inside code-layout alignment jitter."
check = "test crates/poet-eval/src/timing.rs::clean_interleaved_fixture_accepts_real_speedup_and_rejects_layout_shift_bias"
+++
# Harden Poet Eval Reliability, Efficiency, Structure, and Ergonomics

## Current State

Preserve the single-file serverless SQLite architecture (`store-and-workspaces`) and `0o600` workspace privacy model while keeping all ten workspace crates hardened across five verified pillars:

1. **SQLite concurrency, indexing, and operational guardrails.** WAL mode, `busy_timeout`, no-op open checks, atomic `0o600` file creation, dynamic measurement/batch/tag indexes, SQL `--batch last` resolution, batched tag queries, single-transaction read snapshots on `inspect()`, explicit scan/memory bounds, and scan diagnostics.
2. **Measurement-gated SQLite schema v3.** Benchmarked on 20k–200k-run workloads (`sqlite-schema-v3`): narrow source tables (`condition_sets`, `runs` with promoted `batch_id` and `failed`, sparse `run_raw`, `WITHOUT ROWID` `tags` and `reserved_batches`) plus atomically maintained, rebuildable derived tables (`condition_entries` and `batches`) via a single transactional `v2 -> v3` upgrade (`BEGIN IMMEDIATE ... COMMIT`) and explicit `poet-eval migrate` workflow with `0o600` backup snapshots.
3. **Runner, HTTP, background-job, and statistics correctness.** Parameterized `setup` env handling, cell-lifetime service failure and mid-cell crash recovery across standard and `output = "lines"` runs, invalid JSON recorded as `completed = false` without aborting the batch, streaming digests, two-phase copy rendezvous, bounded `LineReader` parsing, reused `ureq::Agent` with constant-memory streaming drains, `launch -> live -> done` background job ordering with `O(limit)` listing, strict mixed-unit/NaN/zero/overflow guards, and optimized rank/summary/report/pairing hot paths.
4. **Schema accuracy, CLI ergonomics, and lean dev/CI.** `poet-eval schema` matches CLI behavior, multi-error spec validation reports field paths and valid choices, `bring_up` surfaces probe errors and service stderr, `parse_bound` supports real unit strings, `summary` accepts repeatable `--group` and `--require-median-at-most`, `record` validates before creating a store, outputs avoid raw `Debug`/JSON leakage, offline schema dev-dependencies exclude network stacks, and tests leave no temp files behind.
5. **Internal crate restructuring.** Core analytics, spec, runner, and CLI crates are split into focused stage-oriented modules with centralized `Run::is_failed()` / `Run::group_key()`, compile-time read-only vs writable SQLite handles, a single side-effect-free poet-workspace lookup helper, and per-command integration tests preserving all public APIs and crate dependency boundaries.

## Rationale & Trade-offs

An audit of all ten workspace crates identified concrete reliability hazards (SQLite lock contention and open-time writes, runner service/setup/lines/gate bugs, background job handoff and flush races, statistical edge cases), avoidable bottlenecks (unindexed SQLite scans, N+1 tag queries, HTTP client setup inside timed windows, quadratic and multi-pass statistics, heavy offline dev-dependencies), usability friction (schema drift, first-error-only spec validation, single-valued summary gates, raw `Debug`/JSON leakage), and monolithic source files.

Rather than adding speculative features or replacing SQLite with a server or custom multi-file storage engine, hardening keeps the single-file serverless architecture intact. Existing SQLite v2 stores migrate losslessly through the transactional v3 upgrade with rebuildable derived tables, without maintaining permanent dual v2/v3 query paths.

## Verification

Each claim (`c1`–`c14`) binds a representative workspace test checked by `cr8map adr verify chrysopoet/eval/hardening`, alongside the full workspace test suite, architecture boundary checks (`crates/poet-eval-cli/tests/architecture.rs`), schema snapshot/drift tests, and post-v2 vs v3 benchmarks recorded in [sqlite-schema-v3.md](sqlite-schema-v3.md).
