# SQLite read memory

Run from the repository root in an isolated scratch workspace. Reserve
256 MiB of free memory and 100 MiB of fixture storage in addition to
normal build requirements. Set `LEDGERBOOK_FIXTURE` to an empty private
scratch directory. Use the project archive for `LEDGERBOOK_DB`. The two
paths must be separate. No live model or external service is involved.

```sh
cargo build --offline --locked --release -p ledgerbook-sqlite --example run_memory
bin=target/release/examples/run_memory
"$bin" seed
"$bin" 1000
```

Check that `"$bin" 20001` fails on the row count before measuring. The
fixture holds 20000 records with one short condition, one number, one
flag and one short text, without a raw input. Each read checks the count,
order and observation count. The 1000-row limit matches the CLI default.
Run seven trials per limit after one warmup, with no competing builds.

```sh
folder=crates/ledgerbook-sqlite/measurements/memory
ledgerbook spec check "$folder/list.toml"
ledgerbook spec run "$folder/list.toml"
ledgerbook summary --measurement ledgerbook-small-run-memory --batch last --require-completed
```

Compare median peak RSS across limits. The difference divided by the
additional records estimates the incremental process cost, including
SQLite cache and allocator effects. This excludes CLI rendering. Keep
the fixture only while readers need it.
