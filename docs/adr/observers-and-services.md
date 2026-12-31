+++
id = "chrysopoet/ledgerbook/observers-and-services"
area = "design"
needs = ["chrysopoet/ledgerbook/store-and-workspaces", "chrysopoet/ledgerbook/spec-and-runner"]

[[claim]]
id = "c1"
text = "Every run records peak_memory, and a passing command with a URL records request times"
check = "test crates/ledgerbook-cli/tests/spec.rs::a_spec_with_a_url_records_request_times_and_peak_memory"

[[claim]]
id = "c2"
text = "A passing run's GET records http_first_byte and http_total"
check = "test crates/ledgerbook-runner/tests/runner/core.rs::a_passing_run_with_a_url_records_the_request_times"

[[claim]]
id = "c3"
text = "A non-2xx HTTP status makes the run not completed and records no http_total"
check = "test crates/ledgerbook-runner/tests/runner/core.rs::a_status_outside_2xx_is_not_a_pass"

[[claim]]
id = "c4"
text = "A run whose command did not pass makes no HTTP request"
check = "test crates/ledgerbook-runner/tests/runner/core.rs::a_request_is_made_only_after_a_command_that_passes"

[[claim]]
id = "c5"
text = "A run-lifetime service is started and stopped around every run"
check = "test crates/ledgerbook-runner/tests/runner/services.rs::a_run_lifetime_starts_and_stops_a_service_around_every_run"

[[claim]]
id = "c6"
text = "The runner waits until the ready URL answers 2xx before the command runs"
check = "test crates/ledgerbook-runner/tests/runner/services.rs::the_runner_waits_until_the_ready_url_answers"

[[claim]]
id = "c7"
text = "A service that never becomes ready makes its runs not completed, without running the command"
check = "test crates/ledgerbook-runner/tests/runner/services.rs::a_service_that_is_never_ready_makes_not_completed_runs_without_running_the_command"

[[claim]]
id = "c8"
text = "Ctrl-C stops the command and the service and exits 130"
check = "test crates/ledgerbook-cli/tests/spec.rs::ctrl_c_stops_the_command_and_the_service_and_exits_130"

[[claim]]
id = "c9"
text = "service_peak_memory is recorded on every run of a spec with a service, with a run lifetime and with a cell lifetime"
check = "test crates/ledgerbook-runner/tests/runner/services.rs::the_peak_memory_of_a_service_is_recorded_on_every_run_with_either_lifetime"

[[claim]]
id = "c10"
text = "A predicted number is converted to the memory unit of what it predicts"
check = "test crates/ledgerbook-runner/tests/runner/services.rs::a_predicted_number_is_converted_to_the_memory_unit_of_what_it_predicts"

[[claim]]
id = "c11"
text = "A failing predictor fails the run, which is recorded without that prediction"
check = "test crates/ledgerbook-runner/tests/runner/services.rs::a_predictor_that_fails_fails_the_run_which_is_recorded_without_that_prediction"

[[claim]]
id = "c12"
text = "A POST sends its body and content type as written"
check = "test crates/ledgerbook-http/src/lib.rs::a_post_arrives_with_its_body_and_its_content_type_as_sent"

[[claim]]
id = "c13"
text = "service_peak_footprint is recorded only with a run lifetime, and only where the port gives it"
check = "test crates/ledgerbook-runner/tests/runner/services.rs::the_footprint_of_a_service_is_recorded_with_a_run_lifetime_when_the_port_gives_it"

[[claim]]
id = "c14"
text = "A body_file is read with its placeholders filled in and its path recorded"
check = "test crates/ledgerbook-runner/tests/runner/services.rs::a_body_file_is_read_with_its_placeholders_filled_in_and_its_path_recorded"

[[claim]]
id = "c15"
text = "A missing or oversized body file fails the run and says why"
check = "test crates/ledgerbook-runner/tests/runner/services.rs::a_missing_or_oversized_body_file_fails_the_run_and_says_why"

[[claim]]
id = "c16"
text = "body_file with a body, or without POST, is refused"
check = "test crates/ledgerbook-spec/tests/spec.rs::a_body_file_with_a_body_or_without_post_is_refused"

[[claim]]
id = "c17"
text = "The runner refuses a prediction it cannot pair with a run before anything runs"
check = "test crates/ledgerbook-runner/tests/runner/services.rs::a_prediction_the_runs_cannot_pair_is_refused_before_anything_runs"

[[claim]]
id = "c18"
text = "Prediction names are unique and none is measured by another"
check = "test crates/ledgerbook-spec/tests/spec.rs::prediction_names_are_unique_and_none_is_measured_by_another"

[[claim]]
id = "c19"
text = "tree_peak_footprint is recorded when sequester gives a figure, and absent otherwise"
check = "test crates/ledgerbook-runner/tests/runner/services.rs::the_tree_footprint_of_a_command_is_recorded_when_sequester_gives_it"

[[claim]]
id = "c20"
text = "tree_peak_footprint is not recorded when sequester gives none"
check = "test crates/ledgerbook-runner/tests/runner/services.rs::the_tree_footprint_is_not_recorded_when_sequester_gives_none"

[[claim]]
id = "c21"
text = "The TLS request offers X25519MLKEM768 first, in a full handshake without a retry"
check = "test crates/ledgerbook-http/src/lib.rs::a_tls_request_offers_the_post_quantum_hybrid_key_exchange_first"
+++
# Process Supervision, Services, HTTP/Memory Observers, and Predictions

## Current State

`ledgerbook-runner` delegates process supervision, readiness polling, output capture, and OS memory accounting to `sequester`, while owning built-in memory/HTTP observers, service lifecycles, and pre-run prediction pairing.

### Process Supervision and Built-in Memory Observers

- **Supervision through `sequester::Program`:** `ledgerbook-run` contains zero `unsafe` code. Commands and services run in isolated process groups (Unix) or Job Objects (Windows) with stdout captured to anonymous temporary files (preventing leaked pipe FDs from hanging reads), Linux parent-death signalling enabled for direct children, and clean Ctrl-C/SIGTERM teardown (`interrupted`, exit 130).
- **Memory units (fractional MiB = 1,048,576 bytes):** All command, service, and tree memory observations are recorded in fractional `MiB` (lower is better) for comparability across historical archives:
  - `peak_memory`: exact OS peak RSS for single-process commands (error on failed syscall; omitted with `copies`).
  - `tree_peak_footprint` (macOS): 5 ms sampled lower bound of physical footprint across the command's descendant tree when supplied by `sequester`, absent otherwise.
  - `service_peak_memory`, `service_peak_footprint` (macOS, `run` lifetime), `service_group_peak_footprint` (macOS) / `service_group_peak_memory` (Linux/Windows), and `service_group_unread`: read when the service stops before recording the run(s).

### Managed Services and HTTP Observers

- **`[service]` table:** Starts foreground services with `lifetime = "cell"` (default, serving all warmup + repeats and attaching peaks after stop) or `lifetime = "run"` (recording `service_ready` in ms). Polls `ready` URL until 2xx or `ready_timeout`; unready services record runs as `completed = false` rather than aborting the grid. Specs with a `[service]` may omit `command`.
- **`[http]` table (`ledgerbook-http` via `ureq` >= 3.6 + `aws-lc-rs`):** Supports `GET` and `POST` with inline `body` or mutually exclusive `body_file` (up to 64 MiB, recording only `http_body_file` path as a condition). Executes only after a passing command while any service is up, recording `http_first_byte` and `http_total` (ms); non-2xx responses fail the run without recording `http_total`. HTTPS offers post-quantum hybrid key exchange `X25519MLKEM768` first in a full handshake without retry.

### Predictions (`[[prediction]]`)

- Executes a JSON-printing predictor command before the service and measured command, extracts a number via RFC 6901 `value` pointer, converts compatible memory units (`bytes`, `KiB`, `MiB`, `GiB`) to match `of`, and stores a `predicted` observation paired with `of`.
- Validated across `ledgerbook-spec` (uniqueness, no self/chained targets) and `ledgerbook-runner::check` (target exists in `RECORDED` for the spec/platform and units convert) before any run starts. A failing predictor marks the run `completed = false` without recording that prediction.

## Rationale & Trade-offs

- **Delegating process control to `sequester`:** Keeps platform `unsafe` code and process-group teardown in one tested library while letting `ledgerbook-runner` test with deterministic fakes.
- **Kernel lifetime peaks over polling where available:** Avoids missing brief memory spikes; only `tree_peak_footprint` is sampled (explicitly documented as a lower bound) because kernels do not track lifetime peaks across arbitrary descendant trees.
- **Anonymous temp files over stdout pipes:** Prevents orphaned descendants holding stdout open from stalling run completion.
- **Two-stage spec validation (`ledgerbook-spec` + `ledgerbook-runner::check`):** Keeps `ledgerbook-spec` decoupled from runner-specific `RECORDED` observer tables while still rejecting unpairable predictions before execution begins.

## Verification

- Memory observers, HTTP `GET`/`POST`/`body_file` rules, service lifetimes, readiness timeouts, Ctrl-C teardown, and prediction pairing/conversion are verified in `crates/ledgerbook-runner/tests/runner/`, `crates/ledgerbook-spec/tests/spec.rs`, and `crates/ledgerbook-cli/tests/spec.rs`.
- `POST` delivery and `X25519MLKEM768` TLS negotiation without retry are verified in `crates/ledgerbook-http/src/lib.rs`.
