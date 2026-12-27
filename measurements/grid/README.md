# Grid size audit

Use the parent project's tracked measurement TOML files at the revision
in grid.toml, excluding Firebox. Count each version 1 spec once. Validate
with the local CLI and independently multiply the named variants and grid
dimensions. Separate other TOML, invalid specs and size refusals. The
95th percentile uses nearest rank. No command in the corpus runs.

Keep the existing 1,000-cell guard if the corpus has no size refusals.
Review any size refusal for a legitimate workload before raising the
limit. A smaller observed maximum alone does not justify breaking
accepted specs. This audit cannot observe uncommitted or abandoned
workloads, and repeat counts can make even a small grid costly.

Run once from the Ledgerbook checkout with the parent project present.
Budget three minutes for a single offline pass.

```sh
cargo build --offline --locked -p ledgerbook-cli
python3.14 measurements/grid/audit.py --check
target/debug/ledgerbook spec check measurements/grid/grid.toml
cr8st --workspace chrysopoet scratch run grid -- target/debug/ledgerbook spec run measurements/grid/grid.toml
```
