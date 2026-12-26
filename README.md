# ledgerbook

Measure a command, keep every run with its conditions, and compare the results with their spread, so you know when a difference is real and when it is noise.

Part of the [chrysopoet](https://github.com/chrysopoet) family.

Stage: incubating.

## Why ledgerbook

- **Says when a difference is noise.** `compare` shows each group's spread and says whether the difference lies outside it.
- **Keeps every run with its conditions,** so a result can be read again and reproduced later.
- **Reads numbers, flags and text from a command's JSON output.** A spec names each value by a JSON pointer, and a run passes only when every named value is there.
- **Counts the text results of each group.** `summary` lists every distinct text value with the number of runs that gave it.
- **Usable as a library** by other programs, with no command involved.

### How it works

A measurement is a spec: a TOML file with a command, a grid of parameters, the runs per cell and a timeout ([spec](crates/ledgerbook-spec/README.md)). The runner expands the grid into cells and runs each cell's command in turn. Programs are started and watched by [sequester](https://github.com/chrysopoet/sequester). Each run is recorded with its conditions and the figures the spec asks for.

Runs are stored in the project's workspace, which [workroom](https://github.com/chrysopoet/workroom) finds. `compare` reads them back and works only on recorded runs. The core crate has no dependencies, and the store and the command are adapters around it ([core](crates/ledgerbook/README.md)).

Use `ledgerbook measurement list` to see every matching batch with its first recorded time and run count. Copy the ID into `ledgerbook list --batch ID` to reuse that exact selection. `--batch last` follows the newest matching record. `measurement list --compact` omits individual batch rows and the JSON `batch_details` field.

Read commands open existing stores without upgrading them. A missing file or incompatible schema is an error. On an exact batch miss, Ledgerbook checks only batch identifiers in other registered workspaces for the current user. JSON errors list every matching workspace and directory in `workspaces`. With `--db` or `LEDGERBOOK_DB`, lookups stay local.

Use `ledgerbook store --json` to see the absolute destination and whether a workspace or standalone database was selected. `run` checks the store before launching the program. If recording fails afterwards, inspect the program's effects before deciding whether to repeat it. Each spec execution reserves a fresh batch ID in that store before work begins.

## Quick start

### Install
Use Rust and the sibling checkouts below. Ledgerbook uses [workroom](https://github.com/chrysopoet/workroom) for project storage. It supports macOS, Linux and Windows. Behaviour was verified on macOS.

```sh
git clone https://github.com/chrysopoet/workroom workroom/src
git clone https://github.com/chrysopoet/sequester sequester/src
git clone https://github.com/chrysopoet/touchmark touchmark/src
git clone https://github.com/chrysopoet/ledgerbook ledgerbook/src
cargo install --locked --path workroom/src/crates/workroom-cli
cargo install --locked --path ledgerbook/src/crates/ledgerbook-cli
```

### Use

In an empty directory with a POSIX shell and Python 3, time a demonstration command under two conditions. Replace it with your program for real comparisons.

```sh
workroom init --name anvil                    # one workspace for the project
cat > bench.toml <<'EOF'
spec = 1
measurement = "cold-load"
command = ["sh", "-c", "echo {model}"]
repeat = 5
timeout = "10m"
output = "none"
[grid]
model = ["devstral", "qwen"]
EOF

ledgerbook spec check bench.toml
result=$(ledgerbook --json spec run bench.toml)
batch=$(printf '%s' "$result" | python3 -c 'import json,sys; print(json.load(sys.stdin)["batch"])')
ledgerbook compare --batch "$batch" --measurement cold-load --observation wall_time --a devstral --b qwen
```

Example output from a longer command follows. The demonstration may find no winner.

```text
devstral  runs=5 n=5 min=218.807 median=225.863 max=394.414 ms (lower is better)
qwen      runs=5 n=5 min=172.690 median=174.849 max=177.905 ms (lower is better)
difference of medians (b - a): -51.013
p (Mann-Whitney rank test, two-sided): 0.008
verdict: qwen is better, and p is at most 0.05
```

## Streaming observations

Use the [prompt module](crates/ledgerbook/src/prompt.rs) to observe a
generation without recording content. Supply a monotonic timestamp and
the number of output bytes in each chunk. Declare whether the provider
counts supplied or evaluated prompt tokens. Reconcile model steps with
independent totals and zero or more tool links per step. Missing readings
remain unknown. The [consumer](crates/ledgerbook-consumer/tests/prompt.rs)
includes examples of cancellation, gaps and duplicate IDs.

## Check the evidence

Read the [measurement workflow](docs/workflow.md) for spec previews, background jobs, recovery, resolved filters, strict coverage and comparison decisions. Add `--selection` to summary, report or compare to inspect counts and filters.

## Explore further

For matched experiments, add `--pair-by case` to compare groups by a shared condition. The checked library entry point `pairing::analyse` and CLI require consistent numeric units and directions and 6 to 512 differing cases. Text output shows excluded runs, unmatched keys and the median of case differences. Add `--pair-coverage` for the same counts and unit in JSON. Default JSON keeps its closed schema.

The exact two-sided signed-rank test drops zero differences and averages tied ranks. It refuses larger inputs without switching methods. The distribution needs n(n+1)+1 entries and cubic work. In Ledgerbook batch `20261222T143310-62fa`, the [release example](crates/ledgerbook/measurements/signed-rank/spec.toml) ran three times per size (32, 128, 256 and 512 positive differences). At the supported limit, process wall time was 29.338–34.318 ms (median 29.463) and peak memory was 3.969–4 MiB (median 3.984). These figures include startup and describe this machine only.

- **Commands and formats:** `ledgerbook --help` lists the commands, and `ledgerbook schema` prints every format and error code.
- **Decisions and parts:** the design is in [`docs/adr/`](docs/adr/), starting with [ADR bdbx](docs/adr/2026-12-03-095415-bdbx-ledgerbook-product.md). Each crate in [`crates/`](crates/) has its own README.

## License

