+++
id = "chrysopoet/ledgerbook/23x5"
area = "design"
needs = ["chrysopoet/ledgerbook/bdbx", "chrysopoet/ledgerbook/dz8c", "chrysopoet/ledgerbook/j3at"]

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
# Observers, services and predictions: what the runner measures beside a command

## Context

[ADR dz8c](2026-12-03-153149-dz8c-spec-and-runner.md) records the time and the exit status of a command. Measurements of servers and of memory need more:

- **Memory is the common question.** The operating system reports a command's own peak, not a sample taken while it runs, so a short spike is not missed. Memory that matters is often not the command's: an inference server holds it, and keeps it in GPU buffers on Apple silicon, where resident memory shows little of it. An engine started by a helper or a sandbox hides it in a process the service started.
- **A request needs a service.** An HTTP timing measures a URL the spec names, and the runner makes the request. An inference server holds its full memory only after it has answered a request, and that request is a POST with a body, sometimes of tens of thousands of tokens.
- **A process left running by a command is a fault.** A process that inherits the pipe of a command's output makes a read of it wait as long as the process lives, and a service that nothing stops is still running when the next run starts another.
- **A program that predicts a value must check its predictions against what was measured,** such as a memory estimate against the memory a run used. The command prints its run before the service stops, so it cannot know the service's memory, and a predictor prints its own JSON, not a run.
- **Starting, timing and stopping processes is needed by more than ledgerbook.** The platform code, with its `unsafe`, is best written and tested once. A supervisor of its own, [sequester](https://github.com/chrysopoet/sequester), has it, and [ADR bdbx](2026-12-03-095415-bdbx-ledgerbook-product.md) says ledgerbook does not keep a copy.
- **ledgerbook makes TLS connections** in one place, the HTTP adapter. The chrysopoet organisation's ADR gmyg decides that every TLS connection uses the post-quantum hybrid key exchange X25519MLKEM768 through `rustls` with its `aws-lc-rs` provider, and that a test checks the group a connection negotiates. Traffic recorded today could otherwise be decrypted by a future quantum computer.

## Current State

### Programs start through sequester

- **The `Program` port is sequester's.** `ledgerbook-run` and `ledgerbook-runner` use the port, its types and its errors from the `sequester` crate. The system adapter is `sequester-process`, which the command and `ledgerbook-consumer` compose. They are path dependencies while both products are developed side by side, as for workroom, and the dependency test of the command lists them. `ledgerbook-run` has no `unsafe` code.
- **The runner waits for a service with sequester's `wait_ready`.** Its probe is a GET of the spec's `ready` URL that answers 2xx, each request limited to the time left and to 2 seconds.
- **What only ledgerbook needs stays in `ledgerbook-run`:** `measure`, reading a run from a command's output, the machine's conditions, the command line a spec records, and `MeasureError`.
- **Errors carry sequester's.** `MeasureError::NotStarted`, `RunnerError::NotStarted` and `RunnerError::ServiceNotStarted` hold a sequester error, and an interruption is matched by its variant, not by an error kind.
- **ledgerbook depends on sequester and never on a sandbox,** so it can be published once sequester is.

### Every process ends with its run

- **A command's standard output is written to an anonymous temporary file, not read through a pipe.** The runner reads the file when the command exits. A process that is still running and holds the file open cannot hold the runner. This applies to `ledgerbook run` and to specs, with or without a time limit.
- **Each program the runner starts, the command and the service, is started in its own process group** (Unix) or in a job object that ends its processes when it closes (Windows). When the command exits, anything it left running is stopped, so a command cannot leave a process behind. When a command is stopped at its time limit, its whole group is stopped.
- **A command that deliberately starts a daemon for later use** is stopped with its run. It must be a `[service]` instead.
- **Standard error** of a command and of a service goes to ledgerbook's standard error. A service's standard output is discarded. Standard input is empty.

### Observers recorded for every run

Keep fractional MiB (1,048,576 bytes) for command, service and tree memory. In the reference archive, run 24076 records peak_memory, service_peak_memory, tree_peak_footprint and service_peak_footprint in MiB, including fractional values. Changing the stored unit would split comparisons with these records. Convert predictions from bytes, KiB or GiB before comparison. This evidence supports compatibility only. The observations measure different populations and sampling methods, and the archive does not establish a preferred display unit.

- **`peak_memory`:** a number in `MiB`, lower is better, the largest memory the command used. It is the operating system's own figure for the command, exact, not sampled; a system call that fails is an error of the run, never a missing value, reported like a command that cannot be started (`command_not_started`, exit 1). On macOS it is the largest of the command and the processes it waited for. It is not recorded with `copies`.
- **`tree_peak_footprint` (macOS only):** a number in `MiB`, lower is better, for a command run without copies. It is the sum over the command's process and every process below it by parent ID, of the physical footprint, sampled every 5 ms while the command runs, so a lower bound of the tree's peak. It is recorded when sequester gives a figure, and absent otherwise. Its `when` says it is a sampled lower bound, so a reader does not take it for an exact peak. It is the measure for a command whose memory is held below it, such as a VM runner in another process group.
- **`http_first_byte` and `http_total`** (below), when the spec has an `http` request.
- The `RECORDED` table lists every observation the runner records, with its kind, unit, direction, the system it is recorded on and when. `ledgerbook schema` lists it.

### An HTTP request

- **`http` is a table:** `url` (required, `http://` or `https://` without spaces; anything else is `spec_invalid`), `method` (`GET` or `POST`, default `GET`), `body` (text, only with `POST`), `content_type` (default `application/json` when there is a body), and `body_file`. Placeholders are allowed in `body` and in the path of `body_file`. The string form `http = "URL"` is refused with `spec_invalid`, naming the table form.
- **`body_file`** is a path to a file whose bytes are sent as the body. `body` and `body_file` are mutually exclusive, and both need `method = "POST"`. The path is relative to the folder the spec is run from. The file is read when the request is sent, with a limit of 64 MiB; a file that cannot be read, or is over the limit, makes the run fail (`passed` false, the detail on standard error). The file's path, not its contents, is recorded in the condition `http_body_file`, with the grid values filled in, so no secret in a file reaches the store.
- **After a command passes, the runner sends the request once** with the spec's time limit and records `http_first_byte` (milliseconds from sending the request until the response headers arrive; this is the first byte of the body in practice) and `http_total` (milliseconds until the whole body is read). A response outside 2xx, a failed request, or one stopped at the time limit makes the run not passed, with the status or the cause as the reason. A run whose command did not pass makes no request.
- **The request is made while the service is up,** and the service is stopped after it.
- **Layers.** `ledgerbook-http` is the adapter. It implements the `HttpClient` port that `ledgerbook-runner` defines, with `ureq`, and depends on `ledgerbook-runner` only. `ledgerbook-runner` calls the port and depends on no HTTP crate. `ledgerbook-spec` owns the fields and their checks. The port sends a body as bytes with its method and content type.

### Post-quantum key exchange for HTTPS

- **`ledgerbook-http` requires `ureq` 3.6 or later,** whose TLS uses the `aws-lc-rs` provider. A client offers X25519MLKEM768 first, and a server that lacks it still agrees on X25519.
- **A test pins the key exchange.** A local TLS server that accepts only X25519MLKEM768 sees a request from `System` negotiate it in a full handshake, without a retry. A dependency change that drops the group fails the test. The test needs no network and uses two dev-dependencies, `rustls` and `rcgen`, both on `aws-lc-rs`.
- **No setting.** The post-quantum exchange is the default, not a user setting.

### Services

A spec may have a `[service]` table:

```toml
[service]
command = ["./server", "--model", "{model}"]    # argv, no shell; placeholders as in `command`
ready = "http://127.0.0.1:8080/health"          # polled with GET until it answers 2xx
ready_timeout = "5m"                            # required; how long the service may take to be ready
lifetime = "cell"                               # "cell" (default) or "run"
```

- **Start.** The runner starts the service, then polls `ready` every 100 ms until a 2xx answer, an exit of the service, or `ready_timeout`.
- **Lifetime.** With `cell`, one service serves a cell's warm-up and recorded runs, and is stopped after the cell. With `run`, a service is started and stopped around every run, warm-up runs included.
- **The measured command and the `http` request run while the service is up.**
- **Stop.** On Unix the group gets SIGTERM. When its first process has ended, or after 5 seconds, whatever remains gets SIGKILL. The runner waits for this to finish before it goes on, so a service on a fixed port is gone before the next cell starts its own. On Windows the job is terminated at once. A service is also stopped when the spec ends in any way: an error, a panic, or Ctrl-C. A `Service` stops when it is dropped, so no code path can forget to stop it.
- **The service stays in the foreground.** A service that detaches itself ends its first process at once, and the runner then sees it as exited before it was ready.
- **Placeholders** in the service `command` name grid parameters, as in `command`. The URLs are literal.
- **Recorded:** each run has the condition `service` (the command line), and, with `lifetime = "run"`, the observation `service_ready` (ms, lower is better): the time from starting the service until it answered. A `cell` service has no such observation, since its start belongs to no single run.
- **A service whose program cannot be started** stops the spec with exit 1, `service_not_started`. Runs recorded before it stay.
- **A service that exits before it is ready, or is not ready in time:** the runs it was for are recorded as not completed, with only `completed` (false), since no command ran. The reason goes to standard error, and the spec goes on to the next cell. A model that cannot load is a result.
- **A spec may have no `command` when it has a `[service]`.** The run is then the service, its request and its predictions: the runner starts the service, waits until it is ready, sends the `http` request, stops the service and records the run. `passed` is true when the service was ready and the request, if any, answered 2xx. A spec without a service needs a `command`, at its top or in every `[[cell]]` ([ADR yufv](2026-12-06-150927-yufv-measurement-workflow-and-discovery.md)).
- **Linux launcher death.** In `run` and `spec run`, opt into Sequester's parent-death signal. Linux sends SIGKILL to a direct command or service when its launching thread dies, while the setting remains armed. The worker of a detached job survives submission. A killed worker cannot record a final result or run cleanup. Forked descendants can survive. The Linux process group test kills the CLI after the direct child takes a lock and checks that the lock is released.
- **Interruption.** Ctrl-C and SIGTERM stop the run cleanly: the command's group is stopped, the runner stops the service and returns, and the command exits 130 with the error `interrupted`. Runs already recorded stay. `ledgerbook run` and `spec run` handle it.
- **Errors:** `service_not_started` (exit 1), `interrupted` (exit 130), `spec_invalid` (exit 2) for a malformed `[service]`.

### The memory of a service

Every run of a spec with a service records these, read when the service is stopped, whether the run passed or not. The service is stopped before its runs are recorded, so the values are part of the runs. With `lifetime = "cell"` the runs of a cell wait until its service has stopped, so every run of that cell carries the same values, the peak over the whole cell. Each is exact, not sampled, and the schema lists each with the system it is recorded on and when.

- **`service_peak_memory`:** `MiB`, lower is better, the largest resident memory of the service's own process from its start until it was stopped.
- **`service_peak_footprint` (macOS only):** `MiB`, lower is better, the kernel's lifetime peak of the service process's physical footprint. It counts the GPU memory the process holds on Apple silicon, which resident memory does not. It is read when the service has ended, before it is reaped, or else immediately before it is stopped. It is not recorded on Linux and Windows.
- **The service's group:** the processes of the service's process group or job that are still running when it is stopped. A process that ended before, or left the group, is not counted.
  - `service_group_peak_footprint` (macOS): the sum of their lifetime peak physical footprints, in `MiB`.
  - `service_group_peak_memory` (Linux and Windows): the sum of their lifetime peak resident memory, in `MiB`.
  - `service_group_unread` (every system): the number of the group's processes that could not be read, in `processes`, so a run whose figure left processes out says so.
- `service_peak_memory` and `service_peak_footprint` stay the service's own process, so a spec that runs the engine itself keeps its exact figures and the two can be compared. The group figures are for an engine started by a helper, a launcher or a sandbox.

### Predictions

A spec may have `[[prediction]]` tables. Each runs a predictor before the run and records its number against an observation of the run.

| Field | Required | Is |
|---|---|---|
| `name` | yes | The name of the recorded observation, of kind `predicted` |
| `of` | yes | The observation whose value is the measured number: one the runner records, or one the command prints. It must be a number |
| `command` | yes | The predictor: a program and its arguments, no shell, placeholders as in `command`. It prints JSON on standard output |
| `value` | yes | A JSON Pointer (RFC 6901) to the predicted number in that output |
| `unit` | yes | The unit of that number |

- **When it runs:** before the run's service starts and before its command, each time a run is made, warm-up runs included, with the spec's `timeout`. A prediction is made before what it predicts exists.
- **Units:** the predicted number is recorded in the unit of `of`. When the two units differ, both must be memory units (`bytes`, `KiB`, `MiB`, `GiB`, by powers of 1,024) and the number is converted by the core library; otherwise the spec is refused with `spec_invalid`.
- **A predictor that fails** (cannot be started, exits with a failure, is stopped at the limit, prints no JSON, or has no number at `value`) makes the run fail: it is recorded with `completed` false and without that prediction. The detail goes to standard error.
- **When `of` has no value in the run** (the run failed before it was measured), the prediction is not recorded.
- **The predictor is recorded** as the condition `prediction.NAME`, the program as written, with the grid values filled in.
- **`of` may name any observation the runner records,** including the service's memory, footprint and group figures, on the systems that record them. Any program that prints JSON can be a predictor; nothing in ledgerbook knows what it predicts.
- **Two crates check a spec.** `ledgerbook-spec` checks what the format alone decides: the fields, their kinds, unique names, placeholders, and a `name` that is not `of` or another prediction. `ledgerbook-runner` checks what needs its `RECORDED` table, in one function, `check(spec)`: a `name` is not one the runner records; an `of` the runner records is a number that runs of this spec record on this system; the units convert. Every caller that reads a spec calls both before anything runs (`spec check`, `spec run`, `Runner::run`), and a spec is refused with `spec_invalid` either way. An `of` the command prints can only be checked when the command prints it; a unit that does not convert, or a value that is not a number, then stops the spec with `spec_invalid`.
- **How predictions are read back** is in [ADR j3at](2026-12-03-153149-j3at-summary-and-compare.md).

## Consequences

**Positive**
- A spec can measure a server: start it, wait until it is ready, send a request of any size, run a command against it, stop it. Cold-load time is a recorded observation.
- Memory is exact on each supported system, including the memory a server holds in GPU buffers and the memory of an engine started by a helper or a sandbox, with no script of its own.
- No read waits on a process a command left running, with or without a time limit. No run leaves a process behind, including on Ctrl-C.
- A predictor of a server's memory is checked with one spec, and several predictors can be checked against the same measured value in the same run.
- The process code, with its platform calls and `unsafe`, is written and tested once, in sequester. A process failure is matched by its identity, not by an `io::ErrorKind`.
- An HTTP observer's TLS traffic is protected against harvest-now, decrypt-later, and `ring` is not in the shipped build.

**Negative**
- ledgerbook depends on sequester, which must be public before ledgerbook is, and the check across repositories must reach its repository, as it reaches workroom's.
- The Windows code is built, linted and tested under Wine in a container; its behaviour on Windows is not verified.
- SIGKILL prevents the runner from cleaning up. Linux can stop the direct service through its parent-death signal. Descendants can outlive it.
- The footprint exists on macOS only, and the group figure differs between macOS and the other systems, so a comparison across systems compares different things. A measurement that predicts a footprint cannot run on Linux or Windows.
- `tree_peak_footprint` is a lower bound. A run without it may have a `peak_memory` that includes the processes below the command, so a comparison of the two needs that stated.
- The peaks cover the service's whole life, loading included: the memory it needed, not the memory it held at the end. A process that peaked and ended before the stop is missed by the group figures. The footprint counts memory a server keeps for reuse after freeing it.
- A service that starts the process holding the memory as a child is measured wrong by `service_peak_memory`; the group figures or the spec's own start of that process cover it.
- `ureq` does not report the time to the first byte directly; the runner times the call until the headers are read.
- `aws-lc-sys` is in the build in place of `ring`: it needs `cmake` and a C compiler on each system that builds ledgerbook. The first message of a TLS handshake is about 1.2 KB larger, which an observer's `first_byte` time can include.
- The checks of one spec are in two crates, and a caller that uses only `ledgerbook-spec` gets the format's checks without the runner's.

## Alternatives considered

- **Sampling memory** (with `sysinfo`, or the footprint or the group while the run goes on). A peak between samples is missed. Rejected: the kernel keeps the lifetime peak. `tree_peak_footprint` is sampled because no lifetime peak exists for a tree, and is named a lower bound.
- **HTTP timings from the command's own output.** Each command must time its own requests, and the times are not measured the same way. Rejected by the user. **HTTP over `std::net` only** has no HTTPS. Rejected.
- **Time-limit the output read, and keep a pipe.** It does not fix `ledgerbook run`, which has no limit, and a limit that ends a command that has already exited is the wrong outcome. Rejected.
- **A service per spec.** A cell cannot be measured cold, and the grid cannot change the service. Rejected; `lifetime` covers cell and run.
- **No memory of a cell's service.** The first rule: a cell's service had no peak, since its life belonged to no single run, and only a run lifetime recorded one. Rejected: a measurement of a server over several runs needed its memory, and the runs of a cell can wait for it to stop at no real cost.
- **Record a failed service as a spec error.** A grid where one model does not load would stop before the other cells. Rejected: it is a result.
- **A shell string for the service.** Rejected as for the command.
- **A wrapper script per measurement** that starts the server, reads its memory and prints a run, **or a measurement command that reads the server's own counters.** It is the loop ledgerbook exists to replace, one script per engine, and not the server as it runs. Rejected by the user.
- **The command prints the prediction as part of its run.** Every predictor would need a wrapper that prints ledgerbook's format. Rejected. **A mapping from any command's JSON to observations** for predictions is the second way to describe an observation that ADR dz8c rejected; a pointer is used only for a prediction, which a command cannot describe itself.
- **Keep `http = "URL"` beside the table.** Two ways to write the same thing. Rejected.
- **Generate the body in ledgerbook,** such as a word repeated N times. It puts knowledge of a request's content into ledgerbook. Rejected: the file is the spec's.
- **Change `service_peak_memory` to count the group.** The exact figure of the service's own process would be lost, and one name would mean a sum on one system and a single process on another. Rejected. **Run the program that holds the memory as the service** is not possible when the measurement is of that program inside a sandbox.
- **Record the group's footprint for a command, or a sum of per-process peaks, or sample the tree in ledgerbook.** The group is given only for services and misses processes outside the command's group, such as a VM runner; a sum of peaks loses a process that ended earlier without saying so; sampling would duplicate the supervision that sequester owns. Rejected.
- **Keep a copy of the process code, or ledgerbook's own readiness loop.** Two copies drift, and platform code with `unsafe` would be written twice. Rejected. **Convert sequester's errors to `io::Error` at the edge:** the identity of an error would be lost. Rejected. **Depend on a sandbox product that includes the supervisor:** ledgerbook could not be published before it. Rejected.
- **Keep `ureq` 3.5 with a hybrid group set on a custom `rustls` configuration,** or **pass `rustls`'s `prefer-post-quantum` feature.** The `ring` provider has no ML-KEM, and a feature flag is lost easily under `default-features = false`. Rejected. **Check only the configuration:** it would not show what a connection negotiates. Rejected.
- **Move `RECORDED` into `ledgerbook-spec` or into the core.** The spec crate or the core would know what the runner observes, which is the runner's business. Rejected.
