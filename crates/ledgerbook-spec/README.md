# ledgerbook-spec

Measurement specs: parses and checks a spec file, expands its grid, and reads the values a spec's `[[observe]]` entries name from a command's JSON output. It starts nothing and stores nothing. It depends on [`ledgerbook`](../ledgerbook/README.md), for the rules of names and the types of observations, and on `serde_json` to read JSON ([ADR dz8c](../../docs/adr/2026-12-03-153149-dz8c-spec-and-runner.md), [ADR 23x5](../../docs/adr/2026-12-03-153149-23x5-services-observers-and-predictions.md)).

## Local failure replay

The [consumer](../ledgerbook-consumer/tests/replay.rs) captures a failed
script, saves only `replay::Manifest` as local JSON and checks a new trace
against it. Run `cargo test -p ledgerbook-consumer --test replay`.
Use stable bytes for each input and event, including its type. Supply the
exact ordered trace, including the terminal event. A missing payload is
`None`. A shorter complete trace diverges at its end. Indexes start at zero.
Resolve current grants independently before running anything. A manifest
compares identities and never grants authority or starts a process.
Keep manifests local because digests may identify predictable inputs.

## The format

A spec is a TOML file. `ledgerbook schema` prints its JSON Schema under `input.spec`; `ledgerbook spec check FILE` lists the cells it makes and runs nothing.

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

A spec that runs copies of a tool that prints JSON of its own:

```toml
spec = 1
measurement = "sandboxes"
command = ["./run-once", "--json"]
timeout = "5m"
repeat = 3

[[observe]]
name = "memory"
pointer = "/result/memory_mib"
unit = "MiB"
better = "lower"

[[observe]]
name = "ok"
pointer = "/result/ok"
kind = "flag"

[grid]
copies = [1, 4, 8]
```

| Field | Required | Meaning |
|---|---|---|
| `spec` | yes | The format version, `1` |
| `measurement` | yes | A name |
| `command` | yes, unless there is a `[service]` | The program and its arguments. No shell. `{name}` is replaced by the cell's value of grid parameter `name`. Without it, a run is the service, its request and its predictions |
| `timeout` | yes | The time limit of each run: a number and `ms`, `s`, `m` or `h`, more than zero |
| `repeat` | yes | Recorded runs per cell, at least 1 |
| `warmup` | no | Runs per cell that are not recorded. Default 0 |
| `group` | no | An explicit template overrides the default group. Join grid values with `_` or use the measurement name when there are no parameters. |
| `conditions` | no | Facts that hold for every run: names and string values |
| `[http]` | no | A request sent after each command that passes, or, without a command, once the service is ready ([ADR 23x5](../../docs/adr/2026-12-03-153149-23x5-services-observers-and-predictions.md)) |
| `[service]` | no | A service started before the command and stopped after it ([ADR 23x5](../../docs/adr/2026-12-03-153149-23x5-services-observers-and-predictions.md)) |
| `[[prediction]]` | no | A predictor, run before each run, whose number is recorded against an observation of the run |
| `copies` | no | How many copies of the command each run starts at once: a whole number from 1 to 64. Or a grid parameter named `copies` with such values, not both. Not with `[service]`, `[http]` or `[[prediction]]` ([ADR dz8c](../../docs/adr/2026-12-03-153149-dz8c-spec-and-runner.md)) |
| `output` | no | `one` (default): the command prints one run, or one JSON document for `[[observe]]`. `lines`: it prints one such document on each non-empty line, each recorded as a run of its own; `MAX_LINES` (10,000) lines per execution, `MAX_LINE_BYTES` (1 MiB) per line. `repeat` and `warmup` count executions. Not with `copies`, `[http]` or `[[prediction]]`, nor with a `[service]` of lifetime `run`; a `[service]` of lifetime `cell` serves all its lines, each recorded once the service has stopped, with its peak memory ([ADR dz8c](../../docs/adr/2026-12-03-153149-dz8c-spec-and-runner.md)) |
| `[[observe]]` | no | A value read from the command's output, a JSON document of any shape, and recorded as one observation. With entries, the output is not read as a run. Not without a command ([ADR dz8c](../../docs/adr/2026-12-03-153149-dz8c-spec-and-runner.md)) |
| `[grid]` | no | The parameters, each a list of strings, integers, floats or booleans |
| `setup` | no | A command run once, before the first run, not timed. No placeholders. One that fails stops the spec (`setup_failed`) ([ADR yufv](../../docs/adr/2026-12-06-150927-yufv-measurement-workflow-and-discovery.md)) |
| `prepare`, `cleanup` | no | Commands run before and after every run (warm-up runs too), not timed. Placeholders allowed. One that fails makes its run not pass |
| `env` | no | Variables for the command and its steps, such as `{ CARGO_TERM_COLOR = "never" }`. Values may hold placeholders |
| `[[cell]]` | no | Named variants: each `name` is a value of the parameter `cell` (`{cell}`, and the default group), crossed with the grid. A cell may have its own `command`, `env`, `prepare` and `conditions`. Without a top-level `command`, every cell needs one |
| `order`, `seed` | no | `cells` (default), `interleaved` (round after round, every cell once a round) or `shuffled` (each round drawn from `seed`, or from one the runner draws). Recorded as the conditions `order` and `order_seed`. A service of lifetime `cell` needs `cells` |
| `[conditions_from]` | no | Conditions read once at the start: each command's trimmed output, such as `{ kernel = ["uname", "-r"] }` |
| `[digests]` | no | Files whose SHA-256 is recorded at the start, as the condition `NAME_sha256`, such as `{ runner = "target/release/runner" }`; relative to the spec's folder |

The runner records `batch`, `order` and `order_seed` itself, so a spec may not use them as names.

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

| `[[observe]]` field | Required | Meaning |
|---|---|---|
| `name` | yes | The recorded observation. Unique, and not a prediction's name |
| `pointer` | yes | A JSON Pointer (RFC 6901) into the command's output, such as `/result/memory_mib`; `""` is the whole output. Literal: no placeholders |
| `kind` | no | `number` (default): a JSON number. `flag`: `true` or `false`. `text`: a string |
| `unit` | for a number | The unit of the number. Not for a flag or text |
| `better` | no | `lower`, `higher` or `none` (default), for a number. Not for a flag or text |
| `equals` | no | The value the pointer must find for the run to complete: a number for a number, `true` or `false` for a flag, a string for text. A run that finds another value is not completed ([ADR dz8c](../../docs/adr/2026-12-03-153149-dz8c-spec-and-runner.md)) |

## Rules

- **Placeholders:** `{name}` in `command`, in the service `command`, in a predictor's `command`, in the `http` body or body file path, and in `group`. A name that is not in `[grid]` is refused. A literal brace is `{{` or `}}`, and every error about a brace says so.
- **The grid** is every combination of the parameters, visited in name order with the first name changing slowest. A grid over 1000 cells is refused.
- **Each grid value is a condition** of its runs, next to the spec's `conditions`. A name in both is refused.
- **A group must be a name.** A grid whose values make no valid name needs `group`.
- **A cell is named by its group** when the caller chooses cells (`cells_named`, the CLI's `--cell`). A name that no cell's group is refused as `NoSuchCell`, with the groups there are, sorted. A chosen cell keeps its grid position (1-based), which is the `cell` its runs record. A cell with no parameters and no explicit group is selected by the measurement name.
- **A spec holds no secret.** It is a shared file, and the commands in it are recorded as written, with the grid values filled in. Give a secret to a command through its environment, which is never recorded ([ADR tgwx](../../docs/adr/2026-12-03-102438-tgwx-workspaces-and-private-data.md)).
- **`http` is a table.** The string form `http = "URL"` is refused, and the error names the table form.
- **Predictions:** names are unique, and no name is any prediction's `of`. What a spec says of the observations the runner records (a name that is the runner's, an `of` that is not a number or that this spec's runs never record, units that do not convert) is checked by `check` of [`ledgerbook-runner`](../ledgerbook-runner/README.md), which owns that table; `spec check` and `spec run` call it when they read a spec.
- **Copies** are a condition, `copies`, of every run: `conditions_for` adds it for `copies = N`, as a grid value is added for the grid parameter. `copies` is not also a key of `conditions`. `copies_for(cell)` gives a cell's copies, or `None` when the spec names none. How the runner starts and records them is in [`ledgerbook-runner`](../ledgerbook-runner/README.md).
- **Observations from JSON:** `read_observations(stdout)` reads every entry's value from a command's output. It succeeds only when the output is JSON and every pointer finds a value of its entry's kind; otherwise `ObserveError` is `NotJson`, or `Unread` with one `Unread` per entry, naming its pointer and what it found (`JsonKind`, or nothing). A field that a tool renamed is a failure, never a gap. That an entry's name is not one the runner records is checked by `check` of the runner, as for predictions.
- **An unknown field is an error.**
- **The spec's identity:** `sha256_hex` hashes the file's bytes. The runner records it with each run.

## Test

Unit tests cover each rule. Property tests (`tests/properties.rs`) check that a grid makes every combination of its values, or is refused when it is too large, that a time limit means its number and unit, that escaped braces come back unchanged, that copies are read only from 1 to 64 and become a condition, that a pointer escaped as RFC 6901 says reads the number at its path, and that no text, no valid spec with one character changed, and no command output makes the reader panic. A test changes one field of a spec at a time and checks that the schema and the parser accept and refuse the same specs. It does so for a full spec, for one without a command, for one with a body file, for one with copies and `[[observe]]` entries, and for one with a grid of copies; a few changes of two fields at once (both forms of copies, copies with a request or a prediction, `[[observe]]` without a command) are checked too. The schema says the rules between the fields of `http` and of an `[[observe]]` entry, what copies refuse, that `[[observe]]` needs a command, and that a spec needs a command or a service; it does not say the other rules that depend on more than one field (placeholders, name clashes, the cell limit, the names of predictions and of observe entries), which the parser checks.
