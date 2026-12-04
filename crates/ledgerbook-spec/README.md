# ledgerbook-spec

Measurement specs: parses and checks a spec file, and expands its grid. It starts nothing and stores nothing. It depends on [`ledgerbook`](../ledgerbook/README.md) only, for the rules of names ([ADR 0006](../../docs/adr/0006-spec-and-runner.md), [ADR 0015](../../docs/adr/0015-service-memory-requests-and-predictions.md), [ADR 0017](../../docs/adr/0017-service-footprint-and-request-body-file.md)).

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

[http]
url = "http://127.0.0.1:8080/v1/completions"
method = "POST"
body = '{{"model": "{model}", "prompt": "hi", "max_tokens": 1}}'

[service]
command = ["./server", "--model", "{model}"]
ready = "http://127.0.0.1:8080/health"
ready_timeout = "5m"
lifetime = "run"

[[prediction]]
name = "memory_estimate"
of = "service_peak_memory"
command = ["./estimate", "--model", "{model}"]
value = "/memory/total"
unit = "GiB"

[grid]
model = ["devstral-q3ks", "qwen-q4"]
```

| Field | Required | Meaning |
|---|---|---|
| `spec` | yes | The format version, `1` |
| `measurement` | yes | A name |
| `command` | yes, unless there is a `[service]` | The program and its arguments. No shell. `{name}` is replaced by the cell's value of grid parameter `name`. Without it, a run is the service, its request and its predictions |
| `timeout` | yes | The time limit of each run: a number and `ms`, `s`, `m` or `h`, more than zero |
| `repeat` | yes | Recorded runs per cell, at least 1 |
| `warmup` | no | Runs per cell that are not recorded. Default 0 |
| `group` | no | The group of the runs; placeholders allowed. Default: the cell's grid values joined by `_` |
| `conditions` | no | Facts that hold for every run: names and string values |
| `[http]` | no | A request sent after each command that passes, or, without a command, once the service is ready ([ADR 0007](../../docs/adr/0007-observers.md)) |
| `[service]` | no | A service started before the command and stopped after it ([ADR 0008](../../docs/adr/0008-services.md)) |
| `[[prediction]]` | no | A predictor, run before each run, whose number is recorded against an observation of the run |
| `[grid]` | no | The parameters, each a list of strings, integers, floats or booleans |

| `[service]` field | Required | Meaning |
|---|---|---|
| `command` | yes | The program and its arguments. It stays in the foreground. Placeholders as in `command` |
| `ready` | yes | A URL polled with a GET until it answers 2xx |
| `ready_timeout` | yes | How long the service may take to be ready, as `timeout` |
| `lifetime` | no | `cell` (default): one service for a cell. `run`: one around every run |

| `[http]` field | Required | Meaning |
|---|---|---|
| `url` | yes | An `http://` or `https://` URL. Literal: no placeholders |
| `method` | no | `GET` (default) or `POST` |
| `body` | no | Text, only with `POST`. Placeholders as in `command`, so a literal brace is `{{` or `}}`. Not with `body_file` |
| `body_file` | no | The path of a file whose bytes are the body, only with `POST`, such as `prompts/{context}.json`. Relative to the folder the spec is run from; placeholders as in `command`. The runner reads it when it sends the request, up to 64 MiB, and records the path, never the contents, as the condition `http_body_file`. Not with `body` |
| `content_type` | no | The type of the body, only with `body` or `body_file`. Default `application/json` |

| `[[prediction]]` field | Required | Meaning |
|---|---|---|
| `name` | yes | The recorded observation, of kind `predicted`. Its predictor is recorded as the condition `prediction.NAME` |
| `of` | yes | The observation whose value is the measured number: one the runner records, or one the command prints. A number |
| `command` | yes | The predictor and its arguments. No shell. Placeholders as in `command`. It prints JSON on standard output |
| `value` | yes | A JSON Pointer (RFC 6901) to the predicted number in that JSON, such as `/memory/total`; `""` is the whole output |
| `unit` | yes | The unit of that number. It is converted to the unit of `of` when both are memory units (`bytes`, `KiB`, `MiB`, `GiB`) |

## Rules

- **Placeholders:** `{name}` in `command`, in the service `command`, in a predictor's `command`, in the `http` body or body file path, and in `group`. A name that is not in `[grid]` is refused. A literal brace is `{{` or `}}`.
- **The grid** is every combination of the parameters, visited in name order with the first name changing slowest. A grid over 1000 cells is refused.
- **Each grid value is a condition** of its runs, next to the spec's `conditions`. A name in both is refused.
- **A group must be a name.** A grid whose values make no valid name needs `group`.
- **A spec holds no secret.** It is a shared file, and the commands in it are recorded as written, with the grid values filled in. Give a secret to a command through its environment, which is never recorded ([ADR 0009](../../docs/adr/0009-secrets-and-private-data.md)).
- **`http` is a table.** The string form `http = "URL"` is refused, and the error names the table form.
- **Predictions:** names are unique, and no name is any prediction's `of`. What a spec says of the observations the runner records (a name that is the runner's, an `of` that is not a number or that this spec's runs never record, units that do not convert) is checked by `check` of [`ledgerbook-runner`](../ledgerbook-runner/README.md), which owns that table; `spec check` and `spec run` call it when they read a spec.
- **An unknown field is an error.**
- **The spec's identity:** `sha256_hex` hashes the file's bytes. The runner records it with each run.

## Test

Unit tests cover each rule. Property tests (`tests/properties.rs`) check that a grid makes every combination of its values, or is refused when it is too large, that a time limit means its number and unit, that escaped braces come back unchanged, and that no text, and no valid spec with one character changed, makes the reader panic. A test changes one field of a spec at a time and checks that the schema and the parser accept and refuse the same specs. It does so for a full spec, for one without a command, and for one with a body file. The schema says the rules between the fields of `http` and that a spec needs a command or a service; it does not say the other rules that depend on more than one field (placeholders, name clashes, the cell limit, the names of predictions), which the parser checks.
