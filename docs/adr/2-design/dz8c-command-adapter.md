+++
id = "dz8c"
title = "Command adapter: ledgerbook run measures a command"
date = 2026-12-03
needs = ["bdbx", "jxhm"]
amends = []
supersedes = []

[[claims]]
id = "c1"
text = "A run with no command exits 2 with no_command"
check = "test crates/ledgerbook-cli/tests/cli.rs::run_without_a_command_exits_2"

[[claims]]
id = "c2"
text = "A command that cannot be started exits 1 with command_not_started"
check = "test crates/ledgerbook-cli/tests/cli.rs::run_of_a_missing_program_exits_1_with_its_own_code"

[[claims]]
id = "c3"
text = "A failed command exits 1 with command_failed and stores nothing"
check = "test crates/ledgerbook-cli/tests/cli.rs::run_stores_nothing_when_the_command_fails_and_exits_1"

[[claims]]
id = "c4"
text = "Output that is not a run exits 1 with command_output_invalid and stores nothing"
check = "test crates/ledgerbook-cli/tests/cli.rs::run_refuses_output_that_is_not_a_run_and_stores_nothing"
+++
# ADR dz8c: Command adapter: ledgerbook run measures a command

## Context

[ADR bdbx](../1-product/bdbx-ledgerbook-product.md) layer 2: a measurement is a command plus how to read its output. The command's output becomes observations, and the run is recorded with its conditions.

Two ways to read the output were considered: patterns per observation (a regex with named groups), or JSON on standard output. Backward compatibility with existing scripts is not a requirement for now.

## Decision

- **Output is JSON.** The command prints one run on standard output, in the form `record` takes (ADR bdbx layer 1). The command adapter reads it with the same parser as `record`. There is one way to describe an observation, not two.
- **Command shape:** `ledgerbook run [--condition KEY=VALUE]... -- COMMAND [ARGS]...`. The command is started directly, with no shell, so its arguments are exactly those given.
- **Its own crate:** `ledgerbook-run`, the command adapter. It depends on `ledgerbook` and `ledgerbook-json`. The CLI calls it; it does not depend on the CLI. It is the first place a process is started, so the layer 3 runner can use it too.
- **A port for processes.** The adapter calls a `Program` port (start a command with arguments, get its standard output and its exit status). The system implementation is one adapter. Tests use a fake that can fail on demand (not started, exits with an error, prints bad output), so failure handling is tested without a real program.
- **Conditions:** the command line is recorded as the condition `command`. Conditions from the output override it, then `--condition` flags override both, as in `record`.
- **Standard error of the command** goes to ledgerbook's standard error. Standard input is empty.
- **Nothing is recorded on failure.** The store is opened only after the command succeeds, so a failed run leaves no workspace prompt and no partial data.
- **Errors, each with its own code:**
  - `no_command` (exit 2): no command given.
  - `command_not_started` (exit 1): the program could not be started, for example it is not installed.
  - `command_failed` (exit 1): the command exited with a failure status, or was killed by a signal.
  - `command_output_invalid` (exit 1): the command's output is not a valid run. The detail of the parse error is kept for people.

  Exit 1 for the last three: the request was right, and the program the measurement depends on failed (principle 0005).
- **No timing or pass/fail here.** Wall time, memory, and pass or fail from the exit code are observers of layer 3. A run made by `run` records what the command printed.

## Consequences

**Positive**
- A measurement that prints a run needs no storage code, and its command is recorded with it.
- Parsing is one code path, shared with `record`.
- The process is started in one place, so layer 3 and the timing observers reuse it.

**Negative**
- Every script must print JSON. Scripts that print text need a small wrapper until they are ported.
- Standard output is parsed as a whole, so a command that prints anything else on standard output fails the run. Its progress goes to standard error.

## Alternatives considered

- **Patterns per observation.** Existing scripts work unchanged, but it needs a regex language, a second parser, and a rule for each unit. Rejected: two ways to say one thing.
- **Both formats.** Serves both, at the cost of two code paths to keep consistent. Rejected for the same reason.
- **Piping only, with no `run`.** Each script starts its own process and records through `record`. Smaller, but starting, failure handling and the command condition are then written in every script. Rejected.
