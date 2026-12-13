+++
id = "j2u3"
title = "A service's macOS footprint, and bodies from files"
date = 2026-12-04
needs = ["srxx", "s8f8"]
amends = ["s8f8"]
supersedes = []

[[claims]]
id = "c1"
text = "service_peak_footprint is recorded only with a run lifetime, and only where the port gives it"
check = "test crates/ledgerbook-runner/src/lib.rs::the_footprint_of_a_service_is_recorded_with_a_run_lifetime_when_the_port_gives_it"

[[claims]]
id = "c2"
text = "A body_file is read with its placeholders filled in and its path recorded"
check = "test crates/ledgerbook-runner/src/lib.rs::a_body_file_is_read_with_its_placeholders_filled_in_and_its_path_recorded"

[[claims]]
id = "c3"
text = "A missing or oversized body file fails the run and says why"
check = "test crates/ledgerbook-runner/src/lib.rs::a_missing_or_oversized_body_file_fails_the_run_and_says_why"

[[claims]]
id = "c4"
text = "body_file with a body, or without POST, is refused"
check = "test crates/ledgerbook-spec/src/lib.rs::a_body_file_with_a_body_or_without_post_is_refused"
+++
# ADR j2u3: A service's macOS footprint, and bodies from files

## Context

[ADR s8f8](../2-design/s8f8-service-memory-requests-and-predictions.md) records a service's peak resident memory, `service_peak_memory`. Two measurements of an inference server on macOS need more:

- **Memory that resident memory does not show.** A server that keeps its memory in GPU buffers, as MLX does on Apple silicon, shows little of it as resident memory: a server holding a model of 2.1 GiB and a cache of 2.25 GiB had a peak resident memory of 2.45 GiB. The kernel's lifetime peak of the process's physical footprint, which counts its GPU memory, was 7.23 GiB. `/usr/bin/time -l` prints both.
- **A request too large to write in a spec.** A server whose cache grows with the tokens it holds must be sent a prompt of as many tokens as the context being measured, up to tens of thousands. A body of that size does not belong inline in the spec.

The user chose on 2026-12-04 that ledgerbook is extended for both, rather than a measurement script that reads the server's own counters.

## Decision

### The peak physical footprint of a service

- **On macOS, with `lifetime = "run"`, every run records `service_peak_footprint`:** a number in `MiB`, lower is better, the kernel's lifetime peak of the service process's physical footprint (`ri_lifetime_max_phys_footprint` from `proc_pid_rusage`, as `/usr/bin/time -l` reports it). It counts the GPU memory the process holds on Apple silicon, which resident memory does not.
- **It is read when the service has ended, before it is reaped,** so it covers the service's whole life, as `service_peak_memory` does. Where that is not possible, it is read immediately before the service is stopped; nothing the service does while it stops is part of the measurement.
- **The service's process only,** as for `service_peak_memory`.
- **On Linux and Windows it is not recorded.** The table of recorded observations says so, and `schema` lists it with when it is recorded. A prediction whose `of` is `service_peak_footprint` is refused on those systems by the same check as any observation a spec never records ([ADR k5qz](../6-quality/k5qz-prediction-checks-in-the-runner.md)).
- `service_peak_memory` is still recorded beside it, so the two can be compared.

### A request body read from a file

- **`http` gains `body_file`:** a path to a file whose bytes are sent as the body. Placeholders are allowed in the path, such as `prompts/{context}.json`. `body` and `body_file` are mutually exclusive, and both need `method = "POST"`.
- **The path is relative to the folder the spec is run from,** as the spec's commands are.
- **The file is read when the request is sent,** with a limit of 64 MiB. A file that cannot be read, or is over the limit, makes the run fail: it is recorded with `passed` false, and the detail goes to standard error.
- **The file's path, not its contents, is recorded** in the condition `http_body_file`, with the grid values filled in, so a run says which body it sent and no secret in a file reaches the store.

### Interface and layers

- **`ledgerbook-run`** reads the footprint through the `Program` port, with the service's peak resident memory, and stays the only crate with system calls.
- **`ledgerbook-spec`** owns `body_file` and its checks. **`ledgerbook-runner`** reads the file and records the condition; the `HttpClient` port still sends a body as bytes.
- **The table `RECORDED`** gains `service_peak_footprint`, marked as macOS only, and the schema and its snapshot change in the same change.

### Tests

- `ledgerbook-run`, on macOS: a service that allocates a known amount reports at least that amount as its footprint.
- The runner, with fakes: the footprint is recorded with a run lifetime on macOS only; `body_file` is read with its placeholders filled in, its path recorded, and a missing or oversized file fails the run.
- The spec: `body_file` with `body`, or without `POST`, is refused.

## Consequences

**Positive**
- A server that holds GPU memory on macOS is measured by what it holds, with no script of its own.
- A request of any size is sent from a file, and the spec stays readable.

**Negative**
- The footprint exists on macOS only, so a measurement that predicts it cannot run on Linux or Windows. This is a platform difference.
- The footprint counts memory a server keeps for reuse after freeing it, which is memory the machine must hold, but not memory the server is using at the end.

## Alternatives considered

- **A measurement command that reads the server's own counters** (MLX's peak memory) in its own process. Exact for MLX, but one script per engine, and it is not the server as it runs. Rejected by the user.
- **Sampling the footprint while the run goes on.** It misses a peak between samples, as ADR 23x5 rejected for memory. Rejected: the kernel keeps the lifetime peak.
- **Generating the body in ledgerbook,** such as a word repeated N times. It puts knowledge of a request's content into ledgerbook. Rejected: the file is the spec's, made by whoever writes it.
