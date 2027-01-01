+++
id = "chrysopoet/eval/store-and-workspaces"
area = "product"

[[claim]]
id = "c1"
text = "A store file with a newer schema version is refused and left unchanged"
check = "test crates/poet-eval-sqlite/src/tests.rs::a_newer_schema_is_refused_not_changed"

[[claim]]
id = "c2"
text = "The SQLite store passes the same store contract as the in-memory store"
check = "test crates/poet-eval-sqlite/src/tests.rs::the_sqlite_store_passes_the_store_contract"

[[claim]]
id = "c3"
text = "Each crate depends only on the crates it is allowed"
check = "test crates/poet-eval-cli/tests/architecture.rs::every_poet_eval_crate_depends_only_on_its_allowed_crates"

[[claim]]
id = "c4"
text = "A product uses poet-eval through the libraries only, and finds, runs and reads a store"
check = "test crates/poet-eval-consumer/tests/consumer.rs::a_product_finds_the_store_of_its_project_runs_a_spec_and_reads_the_results"

[[claim]]
id = "c5"
text = "Data lives under the home directory's workspace folder, not in the workspace"
check = "test crates/poet-eval-cli/tests/store.rs::a_workspace_stores_its_data_in_the_home_directory_under_its_name"

[[claim]]
id = "c6"
text = "With no workspace, a command stops, names the init command, and creates nothing"
check = "test crates/poet-eval-cli/tests/store.rs::without_a_workspace_commands_say_to_run_poet_workspace_init_and_create_nothing"

[[claim]]
id = "c7"
text = "An explicit --db file overrides the workspace and needs none"
check = "test crates/poet-eval-cli/tests/store.rs::db_still_overrides_the_workspace_without_one"

[[claim]]
id = "c8"
text = "Renaming a workspace keeps its poet-eval data under the new name"
check = "test crates/poet-eval-cli/tests/store.rs::a_workspace_renamed_with_poet_workspace_keeps_poet_evals_data"

[[claim]]
id = "c9"
text = "run records only the program as the command condition, never its arguments"
check = "test crates/poet-eval-run/src/lib.rs::only_the_program_is_recorded_as_the_command_condition_never_its_arguments"

[[claim]]
id = "c10"
text = "A secret passed as a run argument is neither stored, shown, nor in the database"
check = "test crates/poet-eval-cli/tests/store.rs::a_secret_argument_of_run_is_neither_stored_nor_shown"

[[claim]]
id = "c11"
text = "Data directories are 0700 and the store file is 0600"
check = "test crates/poet-eval-cli/tests/store.rs::the_data_directories_and_the_store_are_private_to_the_owner"

[[claim]]
id = "c12"
text = "A stream preserves elapsed time, first output, counter basis and absent readings through cancellation."
check = "test crates/poet-eval-consumer/tests/prompt.rs::observe_stream"

[[claim]]
id = "c13"
text = "A numeric attempt reconciles step totals separately from operations and exposes gaps and contradictions."
check = "test crates/poet-eval-consumer/tests/prompt.rs::reconcile_steps"
+++
# Measurement Store, Workspaces, Privacy, and Stream Reconciliation

## Current State

`poet-eval` is a standalone Rust library suite and CLI for recording, running, summarizing, and statistically comparing measurements across machines and conditions. It owns measurement storage, declarative spec execution, observation parsing, and statistical comparison without depending on any workload-specific domain (models, agents, or inference engines).

### Layered Crate Architecture

- **Zero-dependency core (`poet-eval`):** Domain types (measurement, kind, run, observation, condition, layer precedence, summary/comparison rules, numeric stream observation reconciliation) and the `RunStore` port (`insert`, `get`, `list`).
- **Adapters and ports:** `poet-eval-json` (wire format), `poet-eval-sqlite` (`RunStore` on bundled SQLite with `PRAGMA user_version` schema guard refusing newer versions), `poet-eval-spec`, `poet-eval-runner`, `poet-eval-run`, `poet-eval-http`, `poet-eval-testkit` (in-memory store and store contract), `poet-eval-cli`, and `poet-eval-consumer` (library-only integration tests). Higher layers talk through ports only, enforced by manifest dependency tests.
- **Observation kinds and append-only runs:** Supports `number` (with unit and direction), `flag`, `text`, and `predicted` (paired against a measured value). Every repeated run is stored individually with its raw payload and conditions so spread and noise are never discarded on write.

### Workspace Resolution and Privacy Defaults

- **Workspace-backed location:** `poet_eval_sqlite::locate_store` resolves the project workspace via `poet-workspace`, holds it for the command's duration, and opens `~/.chrysopoet/workspaces/<workspace>/poet-eval/poet-eval.db` without writing inside the project repository. Without a workspace, commands stop without creating files and direct users to `poet-workspace init` or `--db` / `POET_EVAL_DB` (which override workspace resolution).
- **Private permissions and secret hygiene:** Directories created by `poet-eval` use mode `0700` and newly created store files use `0600` on Unix (existing files keep their mode; Windows uses user profile ACLs). `poet-eval run` records only the executable program name as the `command` condition, never its arguments or environment variables, so secrets passed as arguments never enter the store.

### Numeric Stream Reconciliation

- `poet_eval::prompt` accepts provider-agnostic numeric stream events per generation ordinal, recording first nonempty output delay (including reasoning and tool arguments, leaving delay unknown when no output arrives) across completed, cancelled, and failed steps.
- Reconciles step-level token/counter sums against independent totals using the declared prompt basis, distinguishing missing readings from zero reuse, validating tool parent links separately from inference counts, and rejecting duplicate IDs, overflow, and contradictory totals without storing transcripts.

## Rationale & Trade-offs

- **Bundled SQLite behind `RunStore` over JSONL or server DBs:** Provides single-file cross-platform reliability, concurrent locking, and indexed filtering without running a server, while keeping storage replaceable behind the `RunStore` contract.
- **Runner kept alongside the store in separate crates:** Avoids splitting two tightly coupled tools while maintaining clean port boundaries so libraries remain directly composable without the CLI.
- **Program-only command condition rather than secret redaction heuristics:** Heuristics silently miss novel secret shapes; excluding arguments entirely gives a simple, deterministic privacy guarantee (relevant parameters belong in `--condition` or spec `[grid]` values).
- **Workspace storage outside repositories:** Prevents accidental commits of local measurement databases and keeps per-project stores isolated across subdirectories and renames.

## Verification

- Store schema-version refusal, store contract parity, crate dependency boundaries, and library-only consumer flows are verified in `crates/poet-eval-sqlite/src/tests.rs`, `crates/poet-eval-cli/tests/architecture.rs`, and `crates/poet-eval-consumer/tests/consumer.rs`.
- Workspace resolution, `--db` override, rename persistence, argument-secret exclusion, and `0700`/`0600` permissions are verified in `crates/poet-eval-cli/tests/store.rs` and `crates/poet-eval-run/src/lib.rs`.
- Stream observation and step reconciliation invariants are verified in `crates/poet-eval-consumer/tests/prompt.rs`.
