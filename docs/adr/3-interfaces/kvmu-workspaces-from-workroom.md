+++
id = "kvmu"
title = "Workspaces come from workroom"
date = 2026-12-03
needs = ["tgwx", "mw52", "n462"]
amends = ["tgwx", "mw52", "n462"]
supersedes = []

[[claims]]
id = "c1"
text = "Without a workspace, a command names workroom init and creates nothing"
check = "test crates/ledgerbook-cli/tests/cli.rs::without_a_workspace_commands_say_to_run_workroom_init_and_create_nothing"

[[claims]]
id = "c2"
text = "A workspace renamed by workroom keeps ledgerbook's data"
check = "test crates/ledgerbook-cli/tests/cli.rs::a_workspace_renamed_with_workroom_keeps_ledgerbooks_data"
+++
# ADR kvmu: Workspaces come from workroom

## Context

Almost every chrysopoet product keeps data for a project, and a project should have one workspace name in all of them. The workspace rules belong to [workroom](https://github.com/chrysopoet/workroom), which gives each product the folder where it keeps its data for a workspace.

## Decision

- **Workspaces are workroom's.** ledgerbook creates, lists, moves, renames and deletes no workspace. A workspace is managed with the `workroom` command.
- **A command that needs a store finds its workspace from the working directory.** `ledgerbook_sqlite::locate_store` finds the workspace, holds it, and returns the store file: `ledgerbook.db` in ledgerbook's folder of the workspace, `~/.chrysopoet/workspaces/<workspace>/ledgerbook/`. The command and every product that records into ledgerbook use this one rule.
- **Without a workspace, a command stops and says so.** It names `workroom init` and `--db`, and creates nothing. No command asks a question.
- **A command holds its workspace while it uses the store.** The hold is workroom's, and is kept until the command ends, so workroom does not rename or delete the workspace under it.
- **`--db` and `LEDGERBOOK_DB` choose a file without a workspace,** and nothing is held.
- **ledgerbook depends on workroom** through a path dependency while both are developed side by side, and through a git tag once workroom is stable. `ledgerbook-sqlite` depends on workroom's core; the command also depends on `workroom-fs`. The dependency test lists both.
- **Workspace errors are a single `workspace` family in the command's table.** The store-finding cases have their own codes (`no_home`, `no_workspace`, `no_such_directory`, `workspaces_unusable`); any other workroom case has the code `workspace_refused`.

## Consequences

**Positive**
- A project has the same workspace name in ledgerbook as in every other product.
- The workspace rules are kept and tested in one place.
- A workspace is not deleted while ledgerbook writes in it.

**Negative**
- A user creates a workspace with `workroom`, not with ledgerbook.
- ledgerbook cannot be built next to workroom's path dependency in a check that sees only ledgerbook's own directory.

## Alternatives considered

- **Keep a workspace command in ledgerbook, as a thin call to workroom.** One command fewer to learn, but two ways to do one job. Rejected.
- **Ask in a terminal to create a workspace when none is found.** Friendlier, but the command would need its own copy of workroom's prompt and rules. Rejected.
- **Find the store in the command only.** Keeps the library free of workroom, but every product that records into ledgerbook would repeat the rule. Rejected.
