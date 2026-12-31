# Chrysopoet Eval (`poet-eval`)

<p align="center"><img src="docs/emblem.svg" alt="Chrysopoet Eval emblem" width="96" /></p>

Local A/B benchmarking, declarative measurement grids, and exact statistical comparisons. Compare two shell commands in one line with zero configuration, or run repeatable TOML specs backed by a single-file SQLite store.

Track: Start here (standalone CLI & Rust library). Also bundled in [chrysopoet/poet](https://github.com/chrysopoet/poet) (`brew install chrysopoet/tap/poet`).

Part of the [chrysopoet](https://github.com/chrysopoet) family. Stage: public.

## Why poet-eval

- **Zero-config A/B comparisons.** Compare two commands in one line with interleaved runs and an exact Mann-Whitney rank verdict—no spec file or database needed.
- **Exact non-parametric verdicts.** Compare numbers, prediction errors, pass rates, and paired cases with Mann-Whitney, Fisher's exact, and Wilcoxon signed-rank tests.
- **Every run kept with conditions.** Declarative TOML specs record OS, CPU, git commit, digests, and batch IDs in one append-only SQLite file per workspace.
- **Built-in process, HTTP, and memory observers.** Measure wall time, peak RSS, process-tree footprint, HTTP timings, and JSON-pointer fields from arbitrary commands or services.
- **Machine-first CLI and Rust libraries.** Every command supports `--json`, typed error codes, CI gate flags (`--require-better`, `--require-not-worse`), and a self-describing `poet-eval schema`.

### How it works

For quick A/B checks, `poet-eval quick` interleaves both shell commands through [poet-proc](https://github.com/chrysopoet/proc), records wall-clock durations in memory, and evaluates them with the exact two-sided Mann-Whitney rank test. No workspace or database is created.

For full experiments, a TOML spec defines a command, parameter grid, optional service, and JSON-pointer observers; `poet-eval spec run` executes the grid in isolated process groups and records every run (failed runs included) in `~/.chrysopoet/workspaces/<workspace>/poet-eval/poet-eval.db`. Read commands (`summary`, `compare`, `report`) aggregate completed runs and gate regressions by exit code.

## Quick start

### Install

Install via Homebrew (as part of `poet` or standalone `poet-eval`), or build from source with Rust 1.89 or newer:

```sh
brew install chrysopoet/tap/poet          # installs the full suite (or `brew install chrysopoet/tap/poet-eval`)
```

```sh
git clone https://github.com/chrysopoet/eval
cd eval
cargo install --path crates/poet-eval-cli # puts `poet-eval` on your PATH
```

### Use

Compare two commands immediately with zero setup:

```sh
poet-eval quick --runs 5 "sleep 0.02" "true"
```

```text
observation: wall_time
a (sleep 0.02): 5 runs, median 23.140 ms (min 22.410, max 24.890)
b (true): 5 runs, median 2.110 ms (min 1.890, max 2.450)
difference of medians (b - a): -21.03
p (Mann-Whitney rank test, two-sided): 0.0079
verdict: true is better, and p is at most 0.05
```

Add `--json` for structured output matching `poet-eval schema`, or `--warmup N` to discard cold iterations.

## Explore further

- **Go further:** [declarative TOML specs](crates/poet-eval-spec/README.md), [JSON-pointer observers and services](crates/poet-eval-runner/README.md), [measurement workflow guide](docs/workflow.md), and end-to-end recipes in [chrysopoet/examples](https://github.com/chrysopoet/examples).
- **Commands and formats:** `poet-eval --help` lists all commands, and `poet-eval schema` prints every input schema, `--json` output schema, and error code.
- **Crates and architecture:** browse the [workspace crates](crates/) and [architecture decision records](docs/adr/).

## License

Dual-licensed under [Apache-2.0](LICENSE-APACHE) or [MIT](LICENSE-MIT), at your option.
