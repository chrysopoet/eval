+++
id = "tgwx"
title = "Workspaces: a named data directory per project"
date = 2026-12-03
needs = ["jxhm"]
amends = []
supersedes = []

[[claims]]
id = "c1"
text = "Data lives under the home directory's workspace folder, not in the workspace"
check = "test crates/ledgerbook-cli/tests/cli.rs::a_workspace_stores_its_data_in_the_home_directory_under_its_name"

[[claims]]
id = "c2"
text = "With no workspace, a command stops, names the init command, and creates nothing"
check = "test crates/ledgerbook-cli/tests/cli.rs::without_a_workspace_commands_say_to_run_workroom_init_and_create_nothing"

[[claims]]
id = "c3"
text = "An explicit --db file overrides the workspace and needs none"
check = "test crates/ledgerbook-cli/tests/cli.rs::db_still_overrides_the_workspace_without_one"
+++
# ADR tgwx: Workspaces: a named data directory per project

## Context

[ADR jxhm](jxhm-storage-and-layout.md) says one SQLite file holds the runs, and leaves open where it lives. A file in the current directory scatters measurement data across projects, mixes it with source code, and puts it at risk of being committed. The data should be in one known place, kept apart for each project.

Deriving the place from the directory a command runs in did not work. A command run from a subfolder of a project used another store than one run from its main directory, and two projects with the same directory name shared one. A workspace needs a name that is chosen once, is unique, and is found from anywhere inside the workspace.

## Decision

- **A workspace is registered once, by `ledgerbook init`.** It has a **name** and a **main directory**. A workspace has one directory for now. A workspace is where work happens for one project.
- **Data files live in `~/.chrysopoet/workspaces/<name>/ledgerbook/`.** The store is `~/.chrysopoet/workspaces/<name>/ledgerbook/ledgerbook.db`, and other data files go in the same folder. A workspace is one folder, with a folder for each product that keeps data in it, and a folder, `workroom`, with the record of its main directory. `.chrysopoet` is a hidden directory in the home directory, shared by the chrysopoet products. Nothing is written in the workspace itself.
- **`init` suggests the name and the directory.** From where it runs, it takes the nearest directory upwards that contains `.git` (a folder, or a file in a git worktree) as the main directory, and that directory's name as the suggested name. With no `.git` on the way, both come from the current directory. The home directory is never suggested, so a repository kept in the home directory does not claim every folder below it. A character that is not allowed in a name becomes `-` in the suggestion. `--dir PATH` gives the main directory instead, and the suggested name then comes from it.
- **The user can keep the suggestion or give their own name.** `ledgerbook init` shows the directory and the suggested name and reads the answer from the terminal; an empty answer keeps the suggestion. When the suggested name is already taken, the prompt says so and does not offer it as the default. `ledgerbook init --name NAME` gives the name without asking. Without a terminal, as in a script, nothing is asked and `--name` is required (the command-line rules of the organisation's principle 0005).
- **A name is unique.** A name that another workspace has is refused with an error that says the name is already taken, whether it was typed, given with `--name`, or the accepted suggestion. Nothing is created and nothing is changed. Names are compared without regard to letter case, because on some systems `App` and `app` are the same directory. There is no automatic renaming.
- **A name must be safe as a directory name on every supported system:** 1 to 64 characters, letters (ASCII), digits, `_`, `-` and `.`; it starts with a letter or digit, does not end with `.`, and is not a name Windows keeps for devices (`con`, `nul`, `com1`, ...). `.` and `..` are refused. An invalid name is refused with its own error, and nothing is created.
- **A directory has one workspace.** `init` in a directory that already has one is refused, and the error gives its name. The check is on the main directory, so it holds from any folder below it.
- **A directory inside another workspace is refused** unless `--nested` is given, and the error names that workspace. So `init` run from a folder below an existing workspace does not make a second one by mistake. With `--nested`, the nearest workspace wins for each folder.
- **A workspace is found from where a command runs.** Each data directory holds a file, `workspace`, with the full real path of the main directory. A command finds the nearest directory upwards, from the working directory, that has a workspace. So a command run from a subfolder uses the same store as one run from the main directory. The real path is used, so a link to a workspace and the workspace itself are one workspace.
- **Without a workspace, a command stops.** It says there is no workspace for this directory and to run `ledgerbook init`, and creates nothing. It does not fall back to another place. When it runs in a terminal, it first offers to create the workspace, and goes on if the user agrees. In a script it never asks.
- **Moving, renaming, listing and deleting workspaces** are in [ADR mw52](../3-interfaces/mw52-managing-workspaces.md).
- **The directory is the claim.** `init` creates the data directory itself, which fails when the name exists, so two commands starting together cannot both get one name. A directory without a `workspace` file, such as one left by a crash, still holds its name.
- **An explicit location overrides all of this:** `--db FILE`, or the `LEDGERBOOK_DB` environment variable, with the flag winning. It needs no workspace, and `init` does not use it.
- **The home directory** is the user's home on every system (`HOME` on macOS and Linux, `USERPROFILE` on Windows), as the standard library resolves it. When it is unknown, the command stops with its own error that names `--db`.

## Consequences

**Positive**
- Data is in one known place, outside every repository, so it is not committed by accident.
- A project has one store, from every folder in it.
- Two projects never share a store, and a clash is a clear error, not a silent mix.
- The user chooses the name once. It is not derived again from a directory name that can differ between folders or change.
- One rule for macOS, Linux and Windows.

**Negative**
- **A setup step.** Nothing works until `init` has been run, except with `--db`. In a terminal, a command offers to run it.
- **A moved or renamed main directory loses its workspace** until `ledgerbook workspace move` points it at the new place, because the workspace is found by the directory's path ([ADR mw52](../3-interfaces/mw52-managing-workspaces.md)).
- **Without git, the main directory is where `init` ran,** unless `--dir` says otherwise. A command run from a folder above it does not find the workspace.
- **Finding a workspace reads every workspace's `workspace` file.** Measured on a release build: about 3 ms more than with `--db` at 100 workspaces, about 22 ms at 1,000, and about 210 ms at 10,000. That is fine for the number of workspaces one person has. An index is not justified by this (principle 0001 of the organisation says to optimize only what measurements show is slow).

## Alternatives considered

- **The directory the command runs from, named for its last path component.** The first version of this ADR. A subfolder of a project got its own store, and two projects with one directory name shared one. Rejected.
- **The same, with a suffix made from a hash of the path when the name is taken.** Stops sharing, but the name depends on who came first, says nothing to the user, and is not chosen by them. Rejected for an explicit name.
- **The nearest `.git` as the workspace, with no registration.** Finds the project from any folder, but gives the user no say in the name, and the name still clashes. Rejected: it is kept as the suggestion.
- **A marker file in the workspace directory.** Finds the workspace without a registry, but writes into the user's project, which this ADR avoids. Rejected.
- **A hash of the full path in every name.** No clashes, but no name is readable. Rejected.
- **The platform's data directory** (`~/Library/Application Support`, `~/.local/share`, `%APPDATA%`). Standard, but different on each system. The chosen path is the same on every system. Rejected by the user's choice.
- **A file in the current directory.** Mixed with source and easy to commit. Rejected.
