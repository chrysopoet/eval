+++
id = "4fuu"
title = "Concurrent copies, recorded as one run"
date = 2026-12-06
needs = ["um53", "sf4c", "h4c4"]
amends = []
supersedes = []

[[claims]]
id = "c1"
text = "A cell's copies run at the same time, and one run is recorded per repetition"
check = "test crates/ledgerbook-runner/src/lib.rs::copies_run_at_the_same_time_and_one_run_is_recorded_per_repetition"

[[claims]]
id = "c2"
text = "A number that some copies left out or gave in another unit is not combined"
check = "test crates/ledgerbook-runner/src/lib.rs::a_number_some_copies_left_out_or_gave_in_another_unit_is_not_combined"

[[claims]]
id = "c3"
text = "A failing copy fails the run, and the others are still combined"
check = "test crates/ledgerbook-runner/src/lib.rs::a_copy_that_fails_fails_the_run_and_the_others_are_still_combined"

[[claims]]
id = "c4"
text = "copies outside 1 to 64, or not a whole number, is refused"
check = "test crates/ledgerbook-spec/src/lib.rs::copies_outside_1_to_64_or_not_whole_are_refused"

[[claims]]
id = "c5"
text = "copies with a service, request or prediction is refused"
check = "test crates/ledgerbook-spec/src/lib.rs::copies_refuse_a_service_a_request_and_a_prediction"
+++
# ADR 4fuu: Concurrent copies, recorded as one run

## Context

Measuring what several workloads cost together needs them to run at the same time, such as N sandbox runs at once, for the time each takes and the memory each holds. A spec ([ADR um53](../3-interfaces/um53-spec-and-runner.md)) runs one command per cell, one after the other. Doing N at once today needs a shell loop with `&` and `wait`: a measurement loop written by hand, timed by the shell, whose copies' output nothing reads.

Where a copy's memory is held decides who can read it. ampoule reads the processes of a group that still run when it stops them ([ADR h4c4](h4c4-processes-through-ampoule.md)). A copy that starts a helper and waits for it, as a sandbox run does with the process that holds its VM, has already reaped that helper when the copy ends, so the runner reading the copy's group at its end reads nothing. Only the copy knows the memory of what it started. A copy can say it in its run, as every command can.

## Decision

- **A spec may name `copies`,** a whole number from 1 to 64. It is either a number in the spec, or a grid parameter named `copies` whose values are whole numbers in that range. Both at once is refused with `spec_invalid`. A spec without `copies` behaves exactly as today.
- **A cell's copies start together.** For each repetition the runner starts `copies` processes of `command`, the same argv, through ampoule's `Program` port, each on a thread of its own, released at the same moment, and waits until every one has ended or the spec's `timeout` passes. At the timeout ampoule stops each copy that is still running, with everything it started.
- **A copy is read as a command is read.** It passes when it exits 0 in time and prints a run ([ADR um53](../3-interfaces/um53-spec-and-runner.md)); otherwise it fails, and the reason goes to standard error.
- **One run is recorded per repetition, not per copy.** It records:
  - `wall_time`: from releasing the copies until the last one ended, in `ms`, lower is better.
  - `copy_time_median` and `copy_time_max`: the median and the largest of the copies' times, in `ms`, lower is better. A copy's time is the one the runner measured, from its start until it ended.
  - `copies_passed`: how many copies passed, in `copies`, higher is better.
  - `passed`: true only when every copy passed.
  - For each number observation that every copy that passed printed, with one unit among them: `NAME_median`, `NAME_max` and `NAME_sum`, in that unit, with the direction the copies gave. A copy's text, flag and predicted observations are not recorded, nor a number that some copies left out or gave in another unit, so a run never mixes what the copies measured differently.
- **`copies` is a condition** of every run of a spec that names it, so N = 1 against N = 4 is one `compare` of two groups.
- **What a spec with `copies` refuses,** with `spec_invalid`: a `service`, `http` and `prediction`. Each would need its own rule for several copies, and no measurement needs one yet.
- **`peak_memory` is not recorded with `copies`,** since one process's memory does not stand for the copies. `schema` lists each new observation, and says for every observation whether it is recorded with `copies`, without it, or both.

## Consequences

**Positive**
- N workloads at once is one spec, with no loop of the user's own, and each N is one cell.
- The memory of a copy is the figure its own command reads where it is held, summed by the runner, so a sandbox, an engine or a helper is counted the same way.
- `summary` and `compare` apply unchanged.

**Negative**
- `NAME_sum` of memory peaks is an upper bound of the memory held at one time: each copy's peak is exact, but the peaks need not coincide. Its name says it is a sum.
- A copy that cannot print a run needs a wrapper that does.

## Alternatives considered

- **A shell loop in the command** (`sh -c '… & … wait'`). Rejected: it is the measurement loop the principles forbid, and its timing is the shell's.
- **The runner reads the copies' process groups** (each copy's group peak, as [ADR exsx](exsx-the-memory-of-a-services-processes.md) reads a service's). Rejected: it reads only the processes still running at the end, and a copy has reaped its helpers by then, so a sandbox run would read as its own small process.
- **Sampling the copies' memory while they run.** Rejected, as ADR j2u3 rejects it: it misses a peak between samples.
- **One run per copy.** Rejected: the repetition that copies shared would be lost, and `compare` would read N runs of one moment as N independent runs.
- **Starting the copies as a service.** Rejected: a service is one process, ended with the command ([ADR srxx](srxx-services.md)).
