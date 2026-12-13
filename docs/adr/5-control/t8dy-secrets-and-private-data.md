+++
id = "t8dy"
title = "Secrets: no arguments recorded; private data"
date = 2026-12-03
needs = ["tgwx", "dz8c", "um53"]
amends = ["tgwx", "dz8c"]
supersedes = []

[[claims]]
id = "c1"
text = "run records only the program as the command condition, never its arguments"
check = "test crates/ledgerbook-run/src/lib.rs::only_the_program_is_recorded_as_the_command_condition_never_its_arguments"

[[claims]]
id = "c2"
text = "A secret passed as a run argument is neither stored, shown, nor in the database"
check = "test crates/ledgerbook-cli/tests/cli.rs::a_secret_argument_of_run_is_neither_stored_nor_shown"

[[claims]]
id = "c3"
text = "Data directories are 0700 and the store file is 0600"
check = "test crates/ledgerbook-cli/tests/cli.rs::the_data_directories_and_the_store_are_private_to_the_owner"
+++
# ADR t8dy: Secrets: no arguments recorded; private data

## Context

Principle 2 says to protect users' data by default, to give each component the least access it needs, and never to log, trace or commit a secret. Two things in ledgerbook did not meet it:

- **The command line was stored in full.** `ledgerbook run -- COMMAND ARGS` recorded the whole command line as the condition `command` ([ADR dz8c](../2-design/dz8c-command-adapter.md)). A secret passed as an argument, such as a token the shell expanded, was stored in the database and shown by `show` and `list`. A spec run recorded the command and the service command from the spec file ([ADR um53](../3-interfaces/um53-spec-and-runner.md)).
- **The data was readable by other users.** The directories and the store file that ledgerbook created had the system's default mode ([ADR tgwx](../4-data/tgwx-data-location.md)).

The environment of a command is never recorded.

Decided with the user on 2026-12-03.

## Decision

- **`run` records the program, never its arguments.** The condition `command` of a run made by `ledgerbook run` is the first item of the command, as given. Nothing else of the command line is recorded, shown or stored.
- **A spec run records the command as the spec says.** The spec is a file that is shared and committed, so it holds no secret by rule. A secret reaches a command through its environment, which is never recorded. The rule is in the documentation of the spec format.
- **Nothing is guessed.** No argument is inspected for what looks like a secret. A heuristic misses some, and a miss is silent.
- **The data is for its owner.** On systems that have such a mode, every directory that ledgerbook creates for its data (`~/.chrysopoet`, `~/.chrysopoet/workspaces`, each workspace's folder, and each folder in it) is `0700`, and a store file that ledgerbook creates is `0600`. A file that already exists keeps its mode: it is not ledgerbook's to change. Windows keeps the access of the user's profile.
- **Tests check it.** A test passes a secret as an argument of `run`, with a command that succeeds and with one that fails, and checks that no output and no byte of the database holds it. Other tests check the modes.

## Consequences

**Positive**
- A secret in an argument is not stored or shown by ledgerbook.
- Other users of the machine cannot read the measurements.
- No guessing: the rule is one a person can state.

**Negative**
- A run made by `run` does not say how its command was called. The arguments that matter go in `--condition` flags, or in a spec, whose grid values are recorded.
- A secret that is written into a spec file is recorded. The rule is documented, not enforced.
- The standard output of a command is kept as the raw input of its run. A command that prints a secret in its run stores it. That is the command's output, not ledgerbook's.

## Alternatives considered

- **Redact secret-looking arguments.** Keeps full command lines, but it is a heuristic, so it misses some, and a miss is silent. Rejected.
- **Record no command at all.** The safest, but a run could no longer say what ran, except through the spec's hash and the grid values. Rejected.
- **Record the full command line, and warn.** A warning after the fact does not remove the secret from the database. Rejected.
