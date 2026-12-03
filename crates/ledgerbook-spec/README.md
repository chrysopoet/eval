# ledgerbook-spec

Measurement specs: parses and checks a spec file, and expands its grid. It starts nothing and stores nothing. It depends on [`ledgerbook`](../ledgerbook/README.md) only, for the rules of names ([ADR 0006](../../docs/adr/0006-spec-and-runner.md)).

## The format

A spec is a TOML file. `ledgerbook schema` prints its JSON Schema under `spec`; `ledgerbook spec check FILE` lists the cells it makes and runs nothing.

```toml
spec = 1
measurement = "cold-load"
command = ["./bench.sh", "--model", "{model}"]
timeout = "10m"
repeat = 5
warmup = 1
group = "{model}"
conditions = { cache = "cold" }
http = "http://127.0.0.1:8080/ready"

[service]
command = ["./server", "--model", "{model}"]
ready = "http://127.0.0.1:8080/health"
ready_timeout = "5m"
lifetime = "cell"

[grid]
model = ["devstral-q3ks", "qwen-q4"]
```

| Field | Required | Meaning |
|---|---|---|
| `spec` | yes | The format version, `1` |
| `measurement` | yes | A name |
| `command` | yes | The program and its arguments. No shell. `{name}` is replaced by the cell's value of grid parameter `name` |
| `timeout` | yes | The time limit of each run: a number and `ms`, `s`, `m` or `h`, more than zero |
| `repeat` | yes | Recorded runs per cell, at least 1 |
| `warmup` | no | Runs per cell that are not recorded. Default 0 |
| `group` | no | The group of the runs; placeholders allowed. Default: the cell's grid values joined by `_` |
| `conditions` | no | Facts that hold for every run: names and string values |
| `http` | no | A URL requested with a GET after each command that passes ([ADR 0007](../../docs/adr/0007-observers.md)) |
| `[service]` | no | A service started before the command and stopped after it ([ADR 0008](../../docs/adr/0008-services.md)) |
| `[grid]` | no | The parameters, each a list of strings, integers, floats or booleans |

| `[service]` field | Required | Meaning |
|---|---|---|
| `command` | yes | The program and its arguments. It stays in the foreground. Placeholders as in `command` |
| `ready` | yes | A URL polled with a GET until it answers 2xx |
| `ready_timeout` | yes | How long the service may take to be ready, as `timeout` |
| `lifetime` | no | `cell` (default): one service for a cell. `run`: one around every run |

## Rules

- **Placeholders:** `{name}` in `command`, in the service `command` and in `group`. A name that is not in `[grid]` is refused. A literal brace is `{{` or `}}`.
- **The grid** is every combination of the parameters, visited in name order with the first name changing slowest. A grid over 1000 cells is refused.
- **Each grid value is a condition** of its runs, next to the spec's `conditions`. A name in both is refused.
- **A group must be a name.** A grid whose values make no valid name needs `group`.
- **A spec holds no secret.** It is a shared file, and the commands in it are recorded as written, with the grid values filled in. Give a secret to a command through its environment, which is never recorded ([ADR 0009](../../docs/adr/0009-secrets-and-private-data.md)).
- **An unknown field is an error.**
- **The spec's identity:** `sha256_hex` hashes the file's bytes. The runner records it with each run.

## Test

Unit tests cover each rule. Property tests (`tests/properties.rs`) check that a grid makes every combination of its values, or is refused when it is too large, that a time limit means its number and unit, that escaped braces come back unchanged, and that no text, and no valid spec with one character changed, makes the reader panic. A test changes one field of a spec at a time and checks that the schema and the parser accept and refuse the same specs. The schema does not say the rules that depend on more than one field (placeholders, name clashes, the cell limit); the parser checks them.
