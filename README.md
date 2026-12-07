# ledgerbook

Measurements. Records what was measured, under which conditions, and how much the result varies, so results can be compared and charted later.

Part of the [chrysopoet](https://github.com/chrysopoet) family. Stage: incubating ([ADR 0001](docs/adr/0001-ledgerbook-product.md)).

## Golden path

A measurement is a spec: a command, a grid of parameters, and how often to run each cell. The command prints one run as JSON, or any JSON whose fields the spec names, or one of these on each line; `ledgerbook schema` shows the formats. Each project's runs are kept in its workspace, which [workroom](https://github.com/chrysopoet/workroom) makes.

```sh
workroom init --name anvil            # one workspace for each project
cat > bench.toml <<'EOF'
spec = 1
measurement = "cold-load"
command = ["./bench.sh", "{model}"]
timeout = "10m"
repeat = 5

[grid]
model = ["devstral", "qwen"]
EOF
ledgerbook spec run bench.toml        # runs every cell and records every run
ledgerbook compare --measurement cold-load --observation wall_time --a devstral --b qwen
```

Every run is kept with its conditions. `compare` shows the spread of each group, and says when the difference is within the noise.

## Parts

| Component | Is |
|---|---|
| [`ledgerbook`](crates/ledgerbook/README.md) | The core: runs, observations, and the rules for recording and comparing |
| [`ledgerbook-cli`](crates/ledgerbook-cli/README.md) | The `ledgerbook` command |
| [`ledgerbook-spec`](crates/ledgerbook-spec/README.md) | The spec format |
| [`ledgerbook-runner`](crates/ledgerbook-runner/README.md) | Runs a spec and records each run |
| [`ledgerbook-run`](crates/ledgerbook-run/README.md) | Runs a measurement command and reads its run; programs are started by [sequester](https://github.com/chrysopoet/sequester) |
| [`ledgerbook-http`](crates/ledgerbook-http/README.md) | Times an HTTP request |
| [`ledgerbook-json`](crates/ledgerbook-json/README.md) | The JSON form of a run |
| [`ledgerbook-sqlite`](crates/ledgerbook-sqlite/README.md) | The SQLite store, and where a project's store is |
| [`ledgerbook-testkit`](crates/ledgerbook-testkit/README.md) | Test support |
| [`ledgerbook-consumer`](crates/ledgerbook-consumer/README.md) | A test of using ledgerbook as another product would |

## Decisions

The design is recorded in [`docs/adr/`](docs/adr/). Start with [ADR 0001](docs/adr/0001-ledgerbook-product.md).

## Build and test

```sh
cargo install --path crates/ledgerbook-cli    # puts `ledgerbook` on your PATH
cargo fmt --all -- --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace
```

Every test runs in CI (Linux and Windows) and in the local 5-minute group on macOS. None needs a model or the internet.
