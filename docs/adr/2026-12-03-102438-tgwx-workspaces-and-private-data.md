+++
id = "chrysopoet/ledgerbook/tgwx"
area = "data"
needs = ["chrysopoet/ledgerbook/bdbx", "chrysopoet/ledgerbook/dz8c"]

[[claim]]
id = "c1"
text = "Data lives under the home directory's workspace folder, not in the workspace"
check = "test crates/ledgerbook-cli/tests/store.rs::a_workspace_stores_its_data_in_the_home_directory_under_its_name"

[[claim]]
id = "c2"
text = "With no workspace, a command stops, names the init command, and creates nothing"
check = "test crates/ledgerbook-cli/tests/store.rs::without_a_workspace_commands_say_to_run_workroom_init_and_create_nothing"

[[claim]]
id = "c3"
text = "An explicit --db file overrides the workspace and needs none"
check = "test crates/ledgerbook-cli/tests/store.rs::db_still_overrides_the_workspace_without_one"

[[claim]]
id = "c4"
text = "Renaming a workspace keeps its ledgerbook data under the new name"
check = "test crates/ledgerbook-cli/tests/store.rs::a_workspace_renamed_with_workroom_keeps_ledgerbooks_data"

[[claim]]
id = "c7"
text = "run records only the program as the command condition, never its arguments"
check = "test crates/ledgerbook-run/src/lib.rs::only_the_program_is_recorded_as_the_command_condition_never_its_arguments"

[[claim]]
id = "c8"
text = "A secret passed as a run argument is neither stored, shown, nor in the database"
check = "test crates/ledgerbook-cli/tests/store.rs::a_secret_argument_of_run_is_neither_stored_nor_shown"

[[claim]]
id = "c9"
text = "Data directories are 0700 and the store file is 0600"
check = "test crates/ledgerbook-cli/tests/store.rs::the_data_directories_and_the_store_are_private_to_the_owner"
+++
# The store lives in a workroom workspace, and nothing secret is recorded

## Context

[ADR bdbx](2026-12-03-095415-bdbx-ledgerbook-product.md) says one SQLite file holds the runs. A file in the current directory scatters measurement data across projects, mixes it with source code, and puts it at risk of being committed. The data should be in one known place, kept apart for each project.

Almost every chrysopoet product keeps data for a project, and a project should have one workspace name in all of them. The workspace rules belong to [workroom](https://github.com/chrysopoet/workroom), which gives each product the folder where it keeps its data for a workspace.

Principle 2 says to protect users' data by default, to give each component the least access it needs, and never to log, trace or commit a secret. Two things could break it: a secret passed as an argument of a command that ledgerbook records, and data readable by other users of the machine. The environment of a command is never recorded.

## Current State

### Workspaces are workroom's

- **ledgerbook creates, lists, moves, renames and deletes no workspace.** A workspace is managed with the `workroom` command. Its name rules, its main directory, and what happens when a directory moves are workroom's.
- **A command that needs a store finds its workspace from the working directory.** `ledgerbook_sqlite::locate_store` finds the workspace, holds it, and returns the store file. The command and every product that records into ledgerbook use this one rule. A command run from a subfolder uses the same store as one run from the main directory.
- **The store is `~/.chrysopoet/workspaces/<workspace>/ledgerbook/ledgerbook.db`.** Other data files go in the same folder. `.chrysopoet` is a hidden directory in the home directory, shared by the chrysopoet products. Nothing is written in the workspace itself.
- **The home directory** is the user's home on every system (`HOME` on macOS and Linux, `USERPROFILE` on Windows). When it is unknown, the command stops with its own error that names `--db`.
- **Without a workspace, a command stops and says so.** It names `workroom init` and `--db`, and creates nothing. It does not fall back to another place. No command asks a question.
- **A command holds its workspace while it uses the store.** The hold is workroom's, and is kept until the command ends, so workroom does not rename or delete the workspace under it.
- **`--db FILE` and `LEDGERBOOK_DB` choose a file without a workspace,** with the flag winning, and nothing is held.
- **ledgerbook depends on workroom** through a path dependency while both are developed side by side, and through a git tag once workroom is stable. `ledgerbook-sqlite` depends on workroom's core; the command also depends on `workroom-fs`. The dependency test lists both.
- **Workspace errors are a single `workspace` family in the command's table.** The store-finding cases have their own codes (`no_home`, `no_workspace`, `no_such_directory`, `workspaces_unusable`); any other workroom case has the code `workspace_refused`.

### Nothing secret is recorded, and the data is private

- **`run` records the program, never its arguments.** The condition `command` of a run made by `ledgerbook run` is the first item of the command, as given. Nothing else of the command line is recorded, shown or stored.
- **A spec run records the command as the spec says.** The spec is a file that is shared and committed, so it holds no secret by rule. A secret reaches a command through its environment, which is never recorded. The rule is in the documentation of the spec format.
- **Nothing is guessed.** No argument is inspected for what looks like a secret. A heuristic misses some, and a miss is silent.
- **The data is for its owner.** On systems that have such a mode, every directory that ledgerbook creates for its data (`~/.chrysopoet`, `~/.chrysopoet/workspaces`, each workspace's folder, and each folder in it) is `0700`, and a store file that ledgerbook creates is `0600`. A file that already exists keeps its mode: it is not ledgerbook's to change. Windows keeps the access of the user's profile.

## Consequences

**Positive**
- Data is in one known place, outside every repository, so it is not committed by accident.
- A project has one store, from every folder in it, and the same workspace name in every product. Two projects never share a store.
- The workspace rules are kept and tested in one place. A workspace is not deleted while ledgerbook writes in it.
- A secret in an argument is not stored or shown by ledgerbook, and other users of the machine cannot read the measurements.
- One rule for macOS, Linux and Windows. No guessing: the rule is one a person can state.

**Negative**
- A user creates a workspace with `workroom`, not with ledgerbook, and nothing works until one exists, except with `--db`.
- ledgerbook cannot be built next to workroom's path dependency in a check that sees only ledgerbook's own directory.
- A run made by `run` does not say how its command was called. The arguments that matter go in `--condition` flags, or in a spec, whose grid values are recorded.
- A secret that is written into a spec file is recorded. The rule is documented, not enforced.
- The standard output of a command is kept as the raw input of its run. A command that prints a secret in its run stores it. That is the command's output, not ledgerbook's.

## Alternatives considered

- **A file in the current directory.** Mixed with source and easy to commit. Rejected.
- **The platform's data directory** (`~/Library/Application Support`, `~/.local/share`, `%APPDATA%`). Standard, but different on each system. The chosen path is the same on every system. Rejected by the user's choice.
- **A marker file in the project directory.** Finds the workspace without a registry, but writes into the user's project. Rejected.
- **Keep a workspace command in ledgerbook, as a thin call to workroom.** Two ways to do one job. Rejected.
- **Ask in a terminal to create a workspace when none is found.** The command would need its own copy of workroom's prompt and rules. Rejected.
- **Find the store in the command only.** Every product that records into ledgerbook would repeat the rule. Rejected.
- **Redact secret-looking arguments.** A heuristic misses some, and a miss is silent. Rejected.
- **Record no command at all.** A run could no longer say what ran, except through the spec's hash and the grid values. Rejected.
- **Record the full command line, and warn.** A warning after the fact does not remove the secret from the database. Rejected.
