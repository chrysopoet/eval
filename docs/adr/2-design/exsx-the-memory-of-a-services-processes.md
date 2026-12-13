+++
id = "exsx"
title = "A service's memory counts the processes it starts"
date = 2026-12-04
needs = ["s8f8", "j2u3", "h4c4"]
amends = ["s8f8", "j2u3"]
supersedes = []
+++
# ADR exsx: A service's memory counts the processes it starts

## Context

[ADR s8f8](s8f8-service-memory-requests-and-predictions.md) and [ADR j2u3](../4-data/j2u3-service-footprint-and-request-body-file.md) record the memory of the service's own process only, and a process the service starts is not counted. A service that starts the program holding the memory hides it: an engine run under a sandbox helper was recorded at 1.9 MiB of resident memory and 1.3 MiB of footprint, the helper's, while the engine held gigabytes. Measuring an engine in a sandbox needs the memory of the processes the service starts.

ledgerbook starts its services through ampoule ([ADR h4c4](h4c4-processes-through-ampoule.md)). ampoule ADR 0003 makes a stopped service report the lifetime peaks of every process of its group running at the stop: on macOS the sum of their peak footprints, on Linux and Windows the sum of their peak resident memory, and the number of processes it could not read.

The user chose on 2026-12-04 that ledgerbook is extended for this.

## Decision

- **With `lifetime = "run"`, every run also records the service's group,** read when the service is stopped, whether the run passed or not:
  - `service_group_peak_footprint`, on macOS: the sum of the lifetime peak physical footprints of the service's processes, in `MiB`, lower is better.
  - `service_group_peak_memory`, on Linux and Windows: the sum of their lifetime peak resident memory, in `MiB`, lower is better.
  - `service_group_unread`, on every system: the number of the group's processes that could not be read, in `processes`, lower is better. A run whose figure left processes out says so.
- **The service's processes** are those of its process group, or job, still running when it is stopped. A process that ended before, or left the group, is not counted. The table of recorded observations says so, and `schema` lists each with the system it is recorded on and when.
- **`service_peak_memory` and `service_peak_footprint` stay** as they are, the service's own process, so a spec that runs the engine itself keeps its exact figures, and the two can be compared.
- **A prediction may name the new observations in `of`,** on the systems that record them, by the same check as every observation ([ADR k5qz](../6-quality/k5qz-prediction-checks-in-the-runner.md)).
- **`ledgerbook-run`** reads them through ampoule's `Program` port, as it reads the service's own memory. No crate of ledgerbook gains a system call.

## Consequences

**Positive**
- An engine started by a helper, a launcher or a sandbox is measured as it runs, with no change to how it is started.
- The figures are exact peaks of each process, not samples, as ADR j2u3 required of memory.

**Negative**
- The group has a different figure on macOS than on Linux and Windows, as ampoule can read it. A comparison across systems compares different things, as for the footprint today.
- A process that peaked and ended before the stop is missed.
- Three more observations in every run with a service.

## Alternatives considered

- **Changing `service_peak_memory` to count the group.** One name fewer, but the exact figure of the service's own process would be lost, and the same name would mean a sum on one system and a single process on another. Rejected.
- **Sampling the group while the run goes on.** Rejected, as ADR j2u3 rejected it: it misses a peak between samples.
- **Running the program that holds the memory as the service,** as ADR s8f8 says. Not possible when the measurement is of that program inside a sandbox, which only a helper can start.
