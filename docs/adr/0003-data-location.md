---
number: 0003
title: "Data location: one directory per workspace in the home directory"
type: decision
status: Proposed
date: 2026-12-03
amends: []
needs: [0002]
---
# ADR 0003: Data location: one directory per workspace in the home directory

## Context

[ADR 0002](0002-storage-and-layout.md) says one SQLite file holds the runs, and leaves open where it lives. A file in the current directory scatters measurement data across projects, mixes it with source code, and puts it at risk of being committed. The data should be in one known place, kept apart for each project.

## Decision

- **Data files live in `~/.chrysopoet/ledgerbook/<workspace>/`.** The workspace is the directory the command is run from, and `<workspace>` is that directory's name (its last path component).
- **The store is `~/.chrysopoet/ledgerbook/<workspace>/ledgerbook.db`.** Other data files go in the same directory.
- **`.chrysopoet` is a hidden directory** in the home directory, shared by the chrysopoet products, so it does not clutter the home folder.
- **The directory is created when needed.** Nothing is written in the workspace itself.
- **The home directory** is the user's home on every system (`HOME` on macOS and Linux, `USERPROFILE` on Windows), as the standard library resolves it.
- **An explicit location overrides the default:** `--db FILE`, or the `LEDGERBOOK_DB` environment variable. The flag wins over the variable.
- **Fail loudly:** when the home directory is unknown, or the working directory has no name (a filesystem root), the command stops with its own error that names `--db`. It does not fall back to another place.

## Consequences

**Positive**
- Data is in one known place, outside every repository, so it is not committed by accident.
- Each project has its own store, with no setup.
- One rule for macOS, Linux and Windows.

**Negative**
- **Two workspaces with the same directory name share one store**, such as `~/a/app` and `~/b/app`. Their runs mix. `--db` separates them. A fuller key, such as a short hash of the full path, would avoid this but makes the directory names harder to read. Not done now; revisit if it happens.
- Moving or renaming a workspace's directory starts a new store. The old one stays at its old name.
- A command run from a subdirectory uses that subdirectory's name, not the project's.

## Alternatives considered

- **A file in the current directory.** Simple, but it is mixed with source, is easy to commit, and has no common place to find data. Rejected.
- **The platform's data directory** (`~/Library/Application Support`, `~/.local/share`, `%APPDATA%`). Standard, but different on each system and hidden. The chosen path is the same on every system. Rejected by the user's choice.
- **A hash of the full path as the directory name.** No collisions, but unreadable. Rejected for now.

## Open questions

- **Name collisions between workspaces:** whether the first one that happens is enough reason to change the key. The user decides.
- **Finding the project root** from a subdirectory (for example the nearest directory with `.git`). Not decided.
