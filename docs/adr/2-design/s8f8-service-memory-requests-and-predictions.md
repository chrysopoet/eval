+++
id = "s8f8"
title = "A service's peak memory, request bodies, predictions"
date = 2026-12-03
needs = ["dz8c", "um53", "23x5", "srxx", "5952"]
amends = ["um53", "23x5", "srxx"]
supersedes = []

[[claims]]
id = "c1"
text = "service_peak_memory is recorded with a run lifetime, and not with a cell lifetime"
check = "test crates/ledgerbook-runner/src/lib.rs::the_peak_memory_of_a_service_is_recorded_only_with_a_run_lifetime"

[[claims]]
id = "c2"
text = "A predicted number is converted to the memory unit of what it predicts"
check = "test crates/ledgerbook-runner/src/lib.rs::a_predicted_number_is_converted_to_the_memory_unit_of_what_it_predicts"

[[claims]]
id = "c3"
text = "A failing predictor fails the run, which is recorded without that prediction"
check = "test crates/ledgerbook-runner/src/lib.rs::a_predictor_that_fails_fails_the_run_which_is_recorded_without_that_prediction"

[[claims]]
id = "c4"
text = "A POST sends its body and content type as written"
check = "test crates/ledgerbook-http/src/lib.rs::a_post_arrives_with_its_body_and_its_content_type_as_sent"
+++
# ADR s8f8: A service's peak memory, request bodies, predictions

## Context

A program that predicts the memory an inference server will use must check its predictions against the memory the server really used. With a spec today this cannot be done:

- **The memory of a service is not read.** `peak_memory` is the command's own peak ([ADR 23x5](23x5-observers.md)). A server started as the spec's service ([ADR srxx](srxx-services.md)) is where the memory is used, and nothing reads it.
- **The request after the command is a GET.** An inference server holds its full memory only after it has answered a request, and that request is a POST with a body.
- **A prediction cannot be paired with what the runner measured.** A `predicted` observation holds both numbers ([ADR 5952](../3-interfaces/5952-summary-of-predicted.md)), but the command prints its run before the service stops, so it cannot know the service's memory. A predictor also prints its own JSON, not a run.

The user decided on 2026-12-03 that ledgerbook is extended for this, rather than a wrapper script written for one measurement.

## Decision

### The peak memory of a service

- **With `lifetime = "run"`, every run records `service_peak_memory`:** a number in `MiB`, lower is better, the largest resident memory of the service's process from its start until it was stopped. It is read the way `peak_memory` is: from `wait4` on Unix, from the process handle on Windows, after the service has been stopped. It is exact, not sampled.
- **The service is stopped before the run is recorded,** so the value is part of the run. It is recorded whether the run passed or not, when the service was started.
- **With `lifetime = "cell"` it is not recorded,** because the service's life belongs to no single run, as for `service_ready`.
- **The service's process only.** A process the service starts is not counted. The spec runs the program that holds the memory as the service.

### A request with a method and a body

- **`http` is a table:** `url` (required), `method` (`GET` or `POST`, default `GET`), `body` (text, only with `POST`), and `content_type` (default `application/json` when there is a body). Placeholders are allowed in `body`.
- **The string form `http = "URL"` is removed.** It is a breaking change of the spec format, allowed while the product is not public, as the project's compatibility principle says. A spec that uses it is refused with `spec_invalid`, naming the table form.
- **What is recorded does not change:** `http_first_byte`, `http_total`, and `passed` false when the reply is outside 2xx.

### Predictions

A spec may have `[[prediction]]` tables. Each one runs a predictor before the run and records its number against an observation of the run.

| Field | Required | Is |
|---|---|---|
| `name` | yes | The name of the recorded observation, of kind `predicted` |
| `of` | yes | The observation whose value is the measured number: one the runner records, or one the command prints. It must be a number |
| `command` | yes | The predictor: a program and its arguments, no shell, placeholders as in `command`. It prints JSON on standard output |
| `value` | yes | A JSON Pointer (RFC 6901) to the predicted number in that output |
| `unit` | yes | The unit of that number |

- **When it runs:** before the run's service starts and before its command, each time a run is made, warm-up runs included. Its time limit is the spec's `timeout`. A prediction is made before what it predicts exists.
- **Units:** the predicted number is recorded in the unit of `of`. When the two units differ, both must be memory units (`bytes`, `KiB`, `MiB`, `GiB`, by powers of 1,024) and the number is converted; otherwise the spec is refused with `spec_invalid`.
- **A predictor that fails** (cannot be started, exits with a failure, is stopped at the limit, prints no JSON, or has no number at `value`) makes the run fail: it is recorded with `passed` false and without that prediction, as a failed command is. The detail goes to standard error.
- **When `of` has no value in the run** (the run failed before it was measured), the prediction is not recorded.
- **Its predictor is recorded** as the condition `prediction.NAME`, the program as written, with the grid values filled in.
- **A spec is checked when it is read:** names are unique, a `name` is neither a recorded observation nor `of`, and placeholders exist in the grid.

### A spec without a command

- **`command` may be left out when the spec has a `[service]`.** The run is then the service, its request and its predictions: the runner starts the service, waits until it is ready, sends the `http` request, stops the service and records the run. `passed` is true when the service was ready and the request, if any, answered 2xx.
- **A spec without a service still needs a command,** and is refused without one.

### Interface and layers

- **`ledgerbook-spec`** owns the format: the `http` table, `[[prediction]]`, the optional command, and the checks above.
- **`ledgerbook-run`** gives the service's peak memory when a service is stopped, through the `Program` port. It stays the only crate that starts processes. A predictor is started through the same port.
- **`ledgerbook-http`** sends the method, the body and its content type through the `HttpClient` port.
- **`ledgerbook-runner`** owns the order of a run, reading the pointer, the conversion of units, and pairing a prediction with its measured value. The table `RECORDED` gains `service_peak_memory`, so `schema` lists it.
- **The core, `ledgerbook`,** gains the conversion between memory units, so another product reading runs gets the same rule.
- **The schema, its snapshot, the error table and the crates' READMEs** change in the same change.

### Tests

- The runner, with fakes: the order of predictor, service, command, request, stop and record; a prediction paired with the service's memory and with an observation the command prints; unit conversion; each way a predictor fails; a run with no command; `service_peak_memory` only with a run lifetime.
- `ledgerbook-run`, on Unix: a service that allocates a known amount reports at least that amount when stopped.
- `ledgerbook-http`, on a local socket: a POST with its body and content type arrives as sent.
- The spec: every new field and every refusal, including the string form of `http`; property tests that the schema and the parser accept and refuse the same specs.
- `ledgerbook-consumer`: a spec with a service, a predictor and no command, run with the real adapters, gives a `predicted` observation that `summary` reads.

## Consequences

**Positive**
- A predictor of a server's memory is checked with one spec, and read back with `summary` and `compare`, with no script of its own.
- Several predictors can be checked against the same measured value in the same run, and compared.
- Any program that prints JSON can be a predictor; nothing in ledgerbook knows what it predicts.

**Negative**
- Every spec that used `http = "URL"` must be rewritten as a table.
- A service that starts the process holding the memory as a child is measured wrong; the spec must start that process itself.
- The peak covers the service's whole life, its loading included, which is the memory it needed, not the memory it held at the end.

## Alternatives considered

- **Sample the service's resident memory after the request.** It reads the memory held at one moment, which is what earlier measurements used, but it misses a peak during loading, and ADR 23x5 rejected sampling. Rejected.
- **A wrapper script per measurement** that starts the server, reads its memory and prints a run. It is the loop ledgerbook exists to replace. Rejected by the user.
- **The command prints the prediction as part of its run,** with the measured value filled in later. It keeps one format, but the command would need to print ledgerbook's format, so every predictor needs a wrapper. Rejected.
- **A mapping from any command's JSON to observations.** A second way to describe every observation, which ADR dz8c rejected. Rejected: a pointer is used only for a prediction, which a command cannot describe itself.
- **Keep `http = "URL"` beside the table.** Two ways to write the same thing. Rejected.
