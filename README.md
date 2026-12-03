# ledgerbook

Measurements. Records what was measured, under which conditions, and how much the result varies, so results can be compared and charted later.

Part of the [chrysopoet](https://github.com/chrysopoet) family. Status: incubating; see [ADR 0001](docs/adr/0001-ledgerbook-product.md).

## Status

Milestone 1 (ledgerbook ADR 0001, layer 1 and the reader): `record`, `list`, `show`, `summary` and `compare`, on a SQLite store. The command adapter and the spec runner (layers 2 and 3) are not built yet.

## Use

```sh
cargo build --workspace
echo '{"measurement":"cold-load","group":"devstral-q3ks","observations":[{"name":"prompt_ms","kind":"number","value":8944,"unit":"ms","better":"lower"}]}' | target/debug/ledgerbook record
target/debug/ledgerbook summary --measurement cold-load --observation prompt_ms
```

Data is stored in `~/.chrysopoet/ledgerbook/<workspace>/ledgerbook.db`, where the workspace is the name of the directory you run the command from. Use `--db FILE` or `$LEDGERBOOK_DB` to choose another file. See [ADR 0003](docs/adr/0003-data-location.md).

## Test

```sh
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

The design is in [ADR 0001](docs/adr/0001-ledgerbook-product.md), [ADR 0002](docs/adr/0002-storage-and-layout.md) and [ADR 0003](docs/adr/0003-data-location.md).
