# ledgerbook-consumer

A stand-in for a product that depends on ledgerbook, such as `weighhouse`, or a program that uses it through a port. It has no code: its tests are the code. They use the library crates only, never the command, so anything that only the command knows shows up as a test that cannot be written ([ADR n462](../../docs/adr/2026-12-03-153149-n462-reusable-logic-in-libraries.md)).

The organisation's product principle says a product must be usable "without a shim", and that if it is not, the interface is wrong. This crate is that rule, run.

## What the test does

1. Creates a workspace for a project with workroom, and finds its store from a directory below it with `locate_store` of [`ledgerbook-sqlite`](../ledgerbook-sqlite/README.md) ([ADR kvmu](../../docs/adr/2026-12-03-153149-kvmu-workspaces-from-workroom.md)).
2. Writes a measurement spec and runs it. The runner is composed from the adapters a product would choose: sequester's `sequester-process` for processes, [`ledgerbook-http`](../ledgerbook-http/README.md) for requests, [`ledgerbook-sqlite`](../ledgerbook-sqlite/README.md) for the store, and [`ledgerbook-runner`](../ledgerbook-runner/README.md) with [`ledgerbook-spec`](../ledgerbook-spec/README.md).
3. Reads the runs back through the core, summarises them by group, and compares two groups ([`ledgerbook`](../ledgerbook/README.md)).
4. Reads a group without its failed runs, and sees how many were left out ([ADR ezbt](../../docs/adr/2026-12-04-071026-ezbt-summary-reads-the-runs-that-passed.md)).
5. Records predicted and measured numbers, and reads back the error of the predictions of two groups, and which group is closer ([ADR 5952](../../docs/adr/2026-12-03-184730-5952-summary-of-predicted.md)).
6. Runs a spec with a service, a predictor of its memory and no command, with the real adapters, and reads the `predicted` observation back with `summarise` ([ADR s8f8](../../docs/adr/2026-12-04-063737-s8f8-service-memory-requests-and-predictions.md)).
7. Runs a tool that prints JSON of its own as a grid of 1 and 3 concurrent copies, reading its fields with `[[observe]]`, and reads back the copies' numbers, combined, one group per number of copies ([ADR 4fuu](../../docs/adr/2026-12-06-085953-4fuu-concurrent-copies.md), [ADR z86k](../../docs/adr/2026-12-06-085953-z86k-observations-read-from-a-commands-json.md)).
8. Runs tools that print a run on each line, with `output = "lines"`: one that ends well, one that exits 3 and one stopped at its limit, and reads back one run per line, the runs of the stopped one kept, and one run that did not pass for each failure; then compares the pass rates of two groups by their counts ([ADR jmnq](../../docs/adr/2026-12-07-212037-jmnq-many-runs-from-one-command-and-a-comparison-of-pass-rates.md)).
9. Runs a spec under a batch made by the core's rule, asks what the store holds with `describe`, is told the names that exist when it asks for one that does not with `check_names`, and summarises every observation with `summarise_all` ([ADR 3agf](../../docs/adr/2026-12-06-154418-3agf-discovery-and-plain-errors.md)).
10. Times a command whose output is not a run, with `output = "none"`, and reads back runs that passed with only `wall_time`, `passed`, `peak_memory`, and on macOS `tree_peak_footprint` ([ADR anhs](../../docs/adr/2026-12-09-135206-anhs-a-command-whose-output-is-not-read.md)).

It is also the shortest example of how to run a spec from Rust: read `tests/consumer.rs`. The test runs on Unix, because its command is a shell script.
