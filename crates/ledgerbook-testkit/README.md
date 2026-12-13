# ledgerbook-testkit

Test support for ledgerbook. Other components use it as a dev-dependency; nothing ships it. It depends on [`ledgerbook`](../ledgerbook/README.md).

| Item | Is |
|---|---|
| `InMemoryStore` | A store that keeps runs in memory, for tests of the core and of callers |
| `number_run`, `all_kinds_run` | Run fixtures |
| `run_store_contract` | The contract every store passes, `scan` giving what `list` gives included. A store runs it on a fresh, empty store |
| `mutate::each_change` | Calls a check once for every one-field change of a JSON document, to compare a schema with a parser |
| `property` | Checks a property over generated values, with a fixed seed, so the values are the same on every run and a failure can be replayed |
| `generate` | Generators for property tests: finite numbers with the extremes, valid names, and runs that satisfy every rule |

A new store adapter passes `run_store_contract` before it is used ([ADR bdbx](../../docs/adr/2026-12-03-095415-bdbx-ledgerbook-product.md)).
