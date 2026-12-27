# ledgerbook-consumer

## Replay a budget decision

The [scripted comparison](tests/budget.rs) includes timeouts in the cost
of each of eight paired tasks. Both candidates save a median 20 tokens.
The exact two-sided signed-rank p-value is 0.0078125 on these synthetic
inputs. This checks the arithmetic and says nothing about future tasks.

| Replay | Verified | Timeouts | Discarded time | Decision |
|---|---:|---:|---:|---|
| Baseline | 7/8 | 1 | 16 ms | Reference |
| Cheaper with failures | 5/8 | 2 | 48 ms | Reject |
| Cheaper with the same verdict on each task | 7/8 | 1 | 16 ms | Accept for this fixture |

Run `cargo test -p ledgerbook-consumer --test budget`. The decision belongs
to the scripted consumer. No runtime policy changes.

## Failed requests and calibration

Run `cargo test -p ledgerbook-consumer --test failed`. In the
[fixture](tests/failed.rs) the mixed group costs 100 ms including a
70 ms failure. Use `Runs::All` for cost and observed startup peaks.
Use `Runs::Completed` for each phase's calibration. The two completed
requests have a median absolute error of 15% for startup and 5% for
decode. One attempt is excluded. The all-failed group has no estimate.
Join the phase summaries back to the cost groups by name because a phase
that never started can have no row.

## Sign an exported run

Run `cargo test -p ledgerbook-consumer --test signed_export` with the sibling
checkouts listed in the [build instructions](../../README.md).
The [fixture](tests/signed_export.rs) signs the exact JSON text of an exported
run under a dedicated domain. This preserves fractional observations. Keep
the original text for verification and supply the trusted key separately.
Use a new key and distribute the RFC 10073 public key independently. The
verifier rejects old signatures. Review exports before sharing them because
signing leaves their contents visible.

A stand-in for a product that depends on ledgerbook, such as `weighhouse`, or a program that uses it through a port. It has no code: its tests are the code. They use the library crates only, never the command, so anything that only the command knows shows up as a test that cannot be written ([ADR bdbx](../../docs/adr/2026-12-03-095415-bdbx-ledgerbook-product.md)).

The organisation's product principle says a product must be usable "without a shim", and that if it is not, the interface is wrong. This crate is that rule, run.

## What the test does

1. Creates a workspace for a project with workroom, and finds its store from a directory below it with `locate_store` of [`ledgerbook-sqlite`](../ledgerbook-sqlite/README.md) ([ADR tgwx](../../docs/adr/2026-12-03-102438-tgwx-workspaces-and-private-data.md)).
2. Writes a measurement spec and runs it. The runner is composed from the adapters a product would choose: sequester's `sequester-process` for processes, [`ledgerbook-http`](../ledgerbook-http/README.md) for requests, [`ledgerbook-sqlite`](../ledgerbook-sqlite/README.md) for the store, and [`ledgerbook-runner`](../ledgerbook-runner/README.md) with [`ledgerbook-spec`](../ledgerbook-spec/README.md).
3. Reads the runs back through the core, summarises them by group, and compares two groups ([`ledgerbook`](../ledgerbook/README.md)).
4. Reads a group without its failed runs, and sees how many were left out ([ADR j3at](../../docs/adr/2026-12-03-153149-j3at-summary-and-compare.md)).
5. Records predicted and measured numbers, and reads back the error of the predictions of two groups, and which group is closer ([ADR j3at](../../docs/adr/2026-12-03-153149-j3at-summary-and-compare.md)).
   It also checks that every run completed and that the runs that completed gave one digest, with `check_completed` and `check_one_value` ([ADR j3at](../../docs/adr/2026-12-03-153149-j3at-summary-and-compare.md)).
6. Runs a spec with a service, a predictor of its memory and no command, with the real adapters, and reads the `predicted` observation back with `summarise` ([ADR 23x5](../../docs/adr/2026-12-03-153149-23x5-services-observers-and-predictions.md)).
7. Runs a tool that prints JSON of its own as a grid of 1 and 3 concurrent copies, reading its fields with `[[observe]]`, and reads back the copies' numbers, combined, one group per number of copies ([ADR dz8c](../../docs/adr/2026-12-03-153149-dz8c-spec-and-runner.md)).
8. Runs tools that print a run on each line, with `output = "lines"`: one that ends well, one that exits 3 and one stopped at its limit, and reads back one run per line, the runs of the stopped one kept, and one run that did not pass for each failure; then compares the pass rates of two groups by their counts ([ADR dz8c](../../docs/adr/2026-12-03-153149-dz8c-spec-and-runner.md)).
9. Runs a spec under a batch made by the core's rule, asks what the store holds with `describe`, is told the names that exist when it asks for one that does not with `check_names`, and summarises every observation with `summarise_all` ([ADR yufv](../../docs/adr/2026-12-06-150927-yufv-measurement-workflow-and-discovery.md)).
10. Times a command whose output is not a run, with `output = "none"`, and reads back runs that completed with only `wall_time`, `completed`, `peak_memory`, and on macOS `tree_peak_footprint` ([ADR dz8c](../../docs/adr/2026-12-03-153149-dz8c-spec-and-runner.md)).

It is also the shortest example of how to run a spec from Rust: read `tests/consumer.rs`. The test runs on Unix, because its command is a shell script.
