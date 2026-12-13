# ledgerbook-json

The JSON form of a run: what `record` and `run` read, what `show` prints, and how a store keeps observations and conditions. It depends on [`ledgerbook`](../ledgerbook/README.md).

## A run

```json
{
  "measurement": "cold-load",
  "group": "devstral",
  "conditions": {"cache": "warm"},
  "observations": [
    {"name": "prompt_ms", "kind": "number", "value": 8944, "unit": "ms", "better": "lower"}
  ]
}
```

| Field | Required | Holds |
|---|---|---|
| `measurement` | yes | A name |
| `group` | no | A name; runs that repeat one measurement share it |
| `recorded_at_ms` | no | When the run was measured, in whole milliseconds since 1970, not negative, for a run recorded later, such as an import ([ADR sf4c](../../docs/adr/2026-12-03-180725-sf4c-a-run-keeps-its-own-time.md)). Without it, the time it is recorded |
| `conditions` | no | An object whose values are strings |
| `observations` | yes | A list of observations |

| Kind | Fields besides `name` and `kind` |
|---|---|
| `number` | `value`, `unit`, and `better`: `lower`, `higher` or `none` (the default) |
| `flag` | `value`: `true` or `false` |
| `text` | `value`: a string |
| `predicted` | `predicted`, `measured` and `unit` |

An unknown field, kind or `better` is an error. The text of a run is kept as its raw input.

## Contents

- `run_data_from_json`, `run_to_json`, and the functions for observations and conditions.
- `input_schema`: the JSON Schema of a run, generated from the same field lists and kinds the parser checks. `ledgerbook schema` prints it under `input.run`.
- `KINDS` and `DIRECTIONS`, the JSON names of kinds and directions, with `kind_name` and `direction_name`, so every output names them the same.

## Test

A test changes one field of a run at a time (removes it, replaces it, adds one) and checks that the schema and the parser accept and refuse the same runs. Property tests (`tests/properties.rs`) check that every generated run is read back unchanged and accepted by the schema, and that no text, and no valid run with one character changed, makes the parser panic. Another test feeds the parser truncated and corrupted input.
