+++
id = "mw52"
title = "Managing workspaces: list, move, rename and delete"
date = 2026-12-03
needs = ["tgwx"]
amends = []
supersedes = []

[[claims]]
id = "c1"
text = "Renaming a workspace keeps its ledgerbook data under the new name"
check = "test crates/ledgerbook-cli/tests/cli.rs::a_workspace_renamed_with_workroom_keeps_ledgerbooks_data"
+++
# ADR mw52: Managing workspaces: list, move, rename and delete

## Context

[ADR tgwx](../4-data/tgwx-data-location.md) creates a workspace with `ledgerbook init` and finds it by its main directory's path. Without more, a workspace cannot be moved, renamed, listed or removed. A project directory that is moved or renamed loses its workspace, and its old name stays taken.

## Decision

Four commands under `ledgerbook workspace`. None uses `--db`, and none needs a workspace to exist for the current directory.

- **`list`** shows every workspace: its name and its main directory. A workspace whose main directory no longer exists is marked `(missing)`.
- **`move NAME`** points the workspace at another main directory and keeps its data and its name. The directory is `--dir PATH`, or, without it, the one `init` would suggest from the current directory. The same rules as `init` apply: a directory has one workspace, and a directory inside another workspace needs `--nested`. Moving a workspace to where it already is changes nothing.
- **`rename OLD NEW`** changes the name and moves the data directory with it. `NEW` follows the name rules and uniqueness of ADR tgwx. A change of letter case only (`app` to `App`) is allowed.
- **`delete NAME`** removes the workspace and all its data. It asks the user to type the workspace's name, or takes `--yes`; without a terminal, `--yes` is required. The data directory is renamed out of the way in one step before it is removed, so an interruption never leaves half a workspace. A wrong answer is refused, and nothing is removed. It never touches the workspace's main directory or any file in it. Runs are still never deleted one by one ([ADR jxhm](../4-data/jxhm-storage-and-layout.md)): deleting a workspace removes its store as a whole.
- **A name is matched without regard to letter case,** as in ADR tgwx, and the command works on the workspace's real name.
- **Every command has `--json`,** and every refusal has its own error code, as the organisation's principle 0005 requires.
- **Every refusal has its own error:** no such workspace, no such directory, directory already has a workspace, directory inside a workspace, name taken, name invalid, deletion not confirmed. A refusal changes nothing.
- **A command that finds no workspace may offer to create one,** when it runs in a terminal. In a script it stops with the same error as before ([ADR tgwx](../4-data/tgwx-data-location.md)).

## Consequences

**Positive**
- A moved or renamed project keeps its data: `move` re-attaches it.
- A name that is no longer wanted can be freed, by `rename` or `delete`.
- The user can see all workspaces and which ones lost their directory.

**Negative**
- `delete` destroys measurement data, with no undo. The typed confirmation is the only guard.
- Several commands to learn, for work that is rare.
- `move` trusts the user: it does not check that the new directory is the same project.

## Alternatives considered

- **Find a moved project by its git remote or its first commit.** Automatic, but it needs git, guesses wrong for copies and forks, and can attach data to the wrong project. Rejected.
- **`delete` moves the data to a trash directory.** Safer, but it leaves data behind that the user asked to remove, and needs a way to empty it. Rejected for now.
- **`init` takes over a missing workspace when run in a new directory.** Fewer commands, but it hides a decision about someone's data. Rejected.
