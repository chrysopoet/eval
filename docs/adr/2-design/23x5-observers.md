+++
id = "23x5"
title = "Observers: peak memory and HTTP timings"
date = 2026-12-03
needs = ["bdbx", "dz8c", "um53"]
amends = ["um53"]
supersedes = []

[[claims]]
id = "c1"
text = "Every run records peak_memory, and a passing command with a URL records request times"
check = "test crates/ledgerbook-cli/tests/cli.rs::a_spec_with_a_url_records_request_times_and_peak_memory"

[[claims]]
id = "c2"
text = "A passing run's GET records http_first_byte and http_total"
check = "test crates/ledgerbook-runner/src/lib.rs::a_passing_run_with_a_url_records_the_request_times"

[[claims]]
id = "c3"
text = "A non-2xx HTTP status makes the run not passed and records no http_total"
check = "test crates/ledgerbook-runner/src/lib.rs::a_status_outside_2xx_is_not_a_pass"

[[claims]]
id = "c4"
text = "A run whose command did not pass makes no HTTP request"
check = "test crates/ledgerbook-runner/src/lib.rs::a_request_is_made_only_after_a_command_that_passes"
+++
# ADR 23x5: Observers: peak memory and HTTP timings

## Context

[ADR um53](../3-interfaces/um53-spec-and-runner.md) built two observers, wall time and pass or fail, and left peak memory and HTTP timings for their own piece. ADR bdbx lists both among the built-in observers. Decided with the user on 2026-12-03:

- **Peak memory is exact.** The operating system reports the command's own peak, not a sample taken while it runs.
- **HTTP timings measure a URL the spec names.** The runner makes the request.

## Decision

### Peak memory (always recorded)

Every run records `peak_memory`: a number in `MiB`, lower is better, the largest memory the command used.

- **Unix (macOS and Linux):** the runner reaps the child with `wait4` (through the `libc` crate), which returns the child's own resource usage. Its `ru_maxrss` is in bytes on macOS and kibibytes on Linux; both are converted to MiB.
- **Windows:** the child's peak working set is read with `GetProcessMemoryInfo` (`windows-sys`) from its process handle after it exits. The handle keeps the counters readable. This is the same measure as Unix's maximum resident size.
- Calls are isolated in `ledgerbook-run` (the process adapter). Nothing else holds unsafe code.
- A system call that fails is an error of the run, never a missing value. The error is reported like a command that cannot be started (`command_not_started`, exit 1).

### HTTP timings (opt-in, per spec)

A spec may set `http = "http://..."` or `https://...`. After a command passes, the runner requests the URL once with a GET and the spec's time limit, then records:
- `http_first_byte`: milliseconds from sending the request until the response headers arrive.
- `http_total`: milliseconds until the whole body is read.

A response with a status other than 2xx makes the run not passed, with the status as the reason. A request that fails, or is stopped at the time limit, does the same. A run whose command did not pass makes no request, and records no HTTP observations.

The URL is requested after the command exits. A command cannot leave a service running for it: every process a command starts ends with the command ([ADR srxx](srxx-services.md)). A service the request needs is named in the spec's `[service]` table, which the runner starts before the command and stops after the request.

### Crates

- `ledgerbook-run` gains `peak_memory` on the process port's execution. The port is still the one place that starts processes.
- `ledgerbook-http` (new): the HTTP adapter. It implements the `HttpClient` port that `ledgerbook-runner` defines, with `ureq`. It depends on `ledgerbook-runner` only, so dependencies point inward.
- `ledgerbook-runner` defines the `HttpClient` port and calls it. It depends on no HTTP crate.
- `ledgerbook-spec` reads the optional `http` field and refuses a value that does not start with `http://` or `https://`.

### Errors

- `spec_invalid` (exit 2): `http` is not an `http://` or `https://` URL without spaces. As for the other spec fields.

### Tests

- Unix memory: a command that allocates a known amount reports at least that amount, and a command that exits at once reports a small amount. Windows memory has the same two tests, run on the Windows CI job.
- HTTP: a local `TcpListener` serves fixed responses on a thread. Tests cover a 200 with a body, a 500, a refused connection, and a response that is slower than the time limit. No test uses the network.
- The schema and the parser agree on `http`, as for the other fields (ADR um53).

## Consequences

**Positive**
- Memory is measured exactly on each supported system.
- A spec can check a service's latency as well as the command's.

**Negative**
- Unsafe system calls in the process adapter, on two platforms. They are small, isolated and tested.
- New dependencies: `libc`, `windows-sys` and `ureq`.
- `ureq` does not report the time to the first byte directly. The runner times the call until the headers are read. This is the first byte of the body in practice, and the ADR records that it is measured this way.

## Alternatives considered

- **Sampling memory with `sysinfo`.** Safe and portable, but a short spike between samples is missed, so it under-reports. Rejected by the user.
- **HTTP timings from the command's own output.** Needs no new code, but each command must time its own requests, and the times are not measured the same way. Rejected by the user.
- **HTTP over `std::net` only.** No dependency, but no HTTPS. Rejected: many services use HTTPS.
