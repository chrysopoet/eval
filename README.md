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

You need the Rust toolchain. [workroom](https://github.com/chrysopoet/workroom) gives each project a workspace, and ledgerbook needs it. Works on macOS, Linux and Windows; macOS is the one verified in behaviour.

```sh
git clone https://github.com/chrysopoet/workroom workroom/src
git clone https://github.com/chrysopoet/sequester sequester/src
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

## Check the evidence

Add `--selection` to summary, report or compare to inspect resolved filters and counts. `--batch last` picks the newest batched run after filtering, breaking timestamp ties by greater run ID. Unbatched runs cannot win. Pin the returned ID for subsequent commands.

`summary --measurement m --require-coverage latency --expect-group a --expect-group b` requires each named group and explicit `completed=true` plus latency on every selected run. Repeat either flag. Missing evidence yields exit 3 with the result on stdout. Default summaries still include runs without a completion flag. Counts for missing observations and failed runs can overlap.

With `--selection`, compare and report against a baseline show effects (B minus A), sample sizes, units, direction, method, p-value and decision reason. Numeric groups can win on disjoint ranges even when p exceeds 0.05. Paired comparisons use the exact test alone for significance. `--require-not-worse` passes when the other side has no win, including ties and observations without a preferred direction. It does not establish equivalence. A tolerance can separately accept an otherwise losing effect.

## Explore further

For matched experiments, add `--pair-by case` to compare groups by a shared condition. The checked library entry point `pairing::analyse` and CLI require consistent numeric units and directions and 6 to 512 differing cases. Text output shows excluded runs, unmatched keys and the median of case differences. Add `--pair-coverage` for the same counts and unit in JSON. Default JSON keeps its closed schema.

The exact two-sided signed-rank test drops zero differences and averages tied ranks. It refuses larger inputs without switching methods. The distribution needs n(n+1)+1 entries and cubic work. In Ledgerbook batch `20261222T143310-62fa`, the [release example](crates/ledgerbook/examples/signed_rank.toml) ran three times per size (32, 128, 256 and 512 positive differences). At the supported limit, process wall time was 29.338–34.318 ms (median 29.463) and peak memory was 3.969–4 MiB (median 3.984). These figures include startup and describe this machine only.

- **Commands and formats:** `ledgerbook --help` lists the commands, and `ledgerbook schema` prints every format and error code.
- **Decisions and parts:** the design is in [`docs/adr/`](docs/adr/), starting with [ADR bdbx](docs/adr/2026-12-03-095415-bdbx-ledgerbook-product.md). Each crate in [`crates/`](crates/) has its own README.

## License

