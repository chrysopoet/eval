//! JSON Schema for measurement specs, sharing constants and enum vocabularies with validation.

use ledgerbook::domain::MAX_NAME_LEN;
use serde_json::{json, Value as Json};

use crate::{
    BETTER_NAMES, COPIES, DIGEST_SUFFIX, LIFETIME_NAMES, MAX_CELLS, MAX_COPIES, MAX_LINES,
    MAX_LINE_BYTES, METHOD_NAMES, OBSERVE_KIND_NAMES, ORDER_NAMES, OUTPUT_NAMES,
    PREDICTION_CONDITION, VERSION,
};

/// Regex patterns shared across schema fields.
const NAME_CHARS: &str = "[A-Za-z0-9_.-]";
const TIMEOUT_PATTERN: &str = "^[0-9]*[1-9][0-9]*(ms|s|m|h)$";
const URL_PATTERN: &str = "^https?://[^\\s{}]+$";
const POINTER_PATTERN: &str = "^(/([^~]|~[01])*)*$";
const ENV_NAME_PATTERN: &str = "^[A-Za-z_][A-Za-z0-9_]*$";
const HEADER_VALUE_PATTERN: &str = "^[!-~]([ -~]*[!-~])?$";
const NO_PLACEHOLDER_PATTERN: &str = "^([^{}]|\\{\\{|\\}\\})*$";

/// The JSON Schema of a spec, as its TOML text reads when it is taken as JSON. The tests check that
/// it accepts and refuses the same specs as [`crate::Spec::parse`].
pub fn schema() -> Json {
    let scalar = json!({ "type": ["string", "integer", "number", "boolean"] });
    let name_pattern = format!("^{NAME_CHARS}{{1,{MAX_NAME_LEN}}}$");
    let prediction_name_max = MAX_NAME_LEN - PREDICTION_CONDITION.len();
    let prediction_name_pattern = format!("^{NAME_CHARS}{{1,{prediction_name_max}}}$");
    let digest_name_max = MAX_NAME_LEN - DIGEST_SUFFIX.len();
    let digest_name_pattern = format!("^{NAME_CHARS}{{1,{digest_name_max}}}$");
    let group_pattern = format!("^({NAME_CHARS}|\\{{{NAME_CHARS}+\\}})+$");

    json!({
        "$schema": "https://json-schema.org/draft/2020-12/schema",
        "title": "ledgerbook measurement spec",
        "description": format!("A TOML file. `ledgerbook spec run FILE` runs it over its grid; each run is recorded. Rules across fields are checked when the spec is read and are not in this schema: placeholders name grid parameters, batch, order and order_seed are neither a condition nor a grid parameter, a cell's name is used once and a condition of a cell is not a grid parameter, conditions_from and digests names are not conditions or grid parameters, a service of lifetime cell needs order cells, a grid parameter is not also a condition, the grid has at most {MAX_CELLS} cells, prediction names are unique and are neither an observation the runner records nor any prediction's `of`, `of` is a number this spec's runs record on this system, the units of a prediction and its `of` are the same or both memory units, and observe names are unique and are neither an observation the runner records nor a prediction's name (with copies, nor is NAME_median, NAME_max or NAME_sum of a number)."),
        "type": "object",
        "required": ["spec", "measurement", "timeout", "repeat"],
        "anyOf": [
            { "required": ["command"] },
            { "required": ["service"] },
            { "required": ["cell"], "properties": { "cell": { "items": { "required": ["command"] } } } }
        ],
        "allOf": [
            { "not": { "required": ["copies", "grid"], "properties": { "grid": { "required": [COPIES] } } } },
            {
                "if": { "required": ["output"], "properties": { "output": { "const": "lines" } } },
                "then": {
                    "not": {
                        "anyOf": [
                            { "required": ["copies"] },
                            { "required": ["service"], "properties": { "service": { "required": ["lifetime"], "properties": { "lifetime": { "const": "run" } } } } },
                            { "required": ["http"] },
                            { "required": ["prediction"] },
                            { "required": ["grid"], "properties": { "grid": { "required": [COPIES] } } }
                        ]
                    },
                },
            },
            {
                "if": { "required": ["output"], "properties": { "output": { "const": "none" } } },
                "then": { "not": { "required": ["observe"], "properties": { "observe": { "minItems": 1 } } } },
            },
            {
                "if": { "required": ["grid"], "properties": { "grid": { "required": [COPIES] } } },
                "then": { "not": { "anyOf": [{ "required": ["service"] }, { "required": ["http"] }, { "required": ["prediction"] }] } },
            },
        ],
        "dependentSchemas": {
            "copies": {
                "not": { "anyOf": [{ "required": ["service"] }, { "required": ["http"] }, { "required": ["prediction"] }] },
                "properties": { "conditions": { "not": { "required": [COPIES] } } },
            },
            "observe": {
                "anyOf": [
                    { "required": ["command"] },
                    { "required": ["cell"], "properties": { "cell": { "items": { "required": ["command"] } } } }
                ]
            },
            "seed": { "required": ["order"], "properties": { "order": { "const": "shuffled" } } },
        },
        "additionalProperties": false,
        "properties": {
            "spec": { "const": VERSION, "description": "The format version." },
            "measurement": { "type": "string", "pattern": name_pattern },
            "command": {
                "type": "array", "minItems": 1, "items": { "type": "string" },
                "description": "The program and its arguments; no shell. `{name}` is replaced by the cell's value of grid parameter `name`. It may be left out when the spec has a service: the run is then the service, its request and its predictions.",
            },
            "timeout": {
                "type": "string", "pattern": TIMEOUT_PATTERN,
                "description": "The time limit of each run, such as \"10m\". Must be more than zero.",
            },
            "repeat": { "type": "integer", "minimum": 1, "description": "Recorded runs per cell." },
            "warmup": { "type": "integer", "minimum": 0, "description": "Runs per cell that are not recorded." },
            "service": {
                "type": "object",
                "required": ["command", "ready", "ready_timeout"],
                "additionalProperties": false,
                "description": "A service the runner starts before the command and stops after it (ADR 23x5). It must stay in the foreground.",
                "properties": {
                    "command": {
                        "type": "array", "minItems": 1, "items": { "type": "string" },
                        "description": "The program and its arguments; no shell. Placeholders as in the spec's command."
                    },
                    "ready": {
                        "type": "string", "pattern": URL_PATTERN,
                        "description": "A URL polled with GET until it answers 2xx."
                    },
                    "ready_timeout": {
                        "type": "string", "pattern": TIMEOUT_PATTERN,
                        "description": "How long the service may take to be ready, such as \"5m\"."
                    },
                    "lifetime": {
                        "enum": LIFETIME_NAMES,
                        "description": "cell (default): one service per cell. run: a service per run, with the observation service_ready."
                    },
                },
            },
            "http": {
                "type": "object",
                "required": ["url"],
                "additionalProperties": false,
                "description": "A request the runner sends after each command that passes, or, without a command, once the service is ready; its timings are recorded (ADR 23x5, ADR 23x5).",
                "properties": {
                    "url": { "type": "string", "pattern": URL_PATTERN, "description": "The URL; literal, no placeholders." },
                    "method": { "enum": METHOD_NAMES, "description": "GET (default) or POST." },
                    "body": { "type": "string", "description": "The body, only with POST. Placeholders as in command, so a literal brace is {{ or }}. Not with body_file." },
                    "body_file": { "type": "string", "minLength": 1, "description": "The path of a file whose bytes are the body, only with POST, relative to the folder the spec is run from. Placeholders as in command. Read when the request is sent, up to 64 MiB; a file that cannot be read, or is larger, fails the run. The path, not the contents, is recorded as the condition http_body_file (ADR 23x5). Not with body." },
                    "content_type": { "type": "string", "pattern": HEADER_VALUE_PATTERN, "description": "The type of the body; only with body or body_file. Default: application/json." },
                },
                "not": { "required": ["body", "body_file"] },
                "dependentSchemas": {
                    "content_type": { "anyOf": [{ "required": ["body"] }, { "required": ["body_file"] }] },
                    "body": { "required": ["method"], "properties": { "method": { "const": "POST" } } },
                    "body_file": { "required": ["method"], "properties": { "method": { "const": "POST" } } },
                },
            },
            "prediction": {
                "type": "array",
                "description": "Predictors (ADR 23x5). Each runs before every run, prints JSON, and its number is recorded as a predicted observation against the run's value of `of`.",
                "items": {
                    "type": "object",
                    "required": ["name", "of", "command", "value", "unit"],
                    "additionalProperties": false,
                    "properties": {
                        "name": {
                            "type": "string", "pattern": prediction_name_pattern,
                            "description": "The recorded observation, of kind predicted. Its predictor is the condition prediction.NAME."
                        },
                        "of": {
                            "type": "string", "pattern": name_pattern,
                            "description": "The observation whose value is the measured number: one the runner records, or one the command prints. A number."
                        },
                        "command": {
                            "type": "array", "minItems": 1, "items": { "type": "string" },
                            "description": "The predictor and its arguments; no shell. Placeholders as in command. It prints JSON on standard output."
                        },
                        "value": {
                            "type": "string", "pattern": POINTER_PATTERN,
                            "description": "A JSON Pointer (RFC 6901) to the predicted number in the predictor's output."
                        },
                        "unit": {
                            "type": "string", "pattern": "\\S",
                            "description": "The unit of the predicted number. It is converted to the unit of `of` when both are memory units (bytes, KiB, MiB, GiB)."
                        },
                    },
                },
            },
            "copies": {
                "type": "integer", "minimum": 1, "maximum": MAX_COPIES,
                "description": "How many copies of the command each run starts at once, released together (ADR dz8c). One run is recorded for them, and copies is a condition of it. Not with a grid parameter named copies, a service, http or a prediction; copies is not also a condition.",
            },
            "output": {
                "enum": OUTPUT_NAMES,
                "description": format!("What the command prints on standard output (ADR dz8c). none: it is not read but discarded; a run passes when the command exits 0 in time, and holds only what the runner records (wall_time, peak_memory, completed, and an http request's timings); not with [[observe]]. one (default): one run, or one JSON document for the [[observe]] entries. lines: JSON Lines, one such document on each non-empty line, each recorded as a run of its own as soon as it is read (with a service of lifetime cell, once the cell's service has stopped, so that each carries its peak memory), with the cell's group and conditions and the batch; recorded_at_ms is when the line was read unless the line gives its own. A line that is not valid JSON, or in which a pointer finds no value of its kind, is a run that did not pass, and the lines after it are still read. A command that exits other than 0, or runs past its time limit, adds one run that did not pass; the runs before it stay, also when it is interrupted. A prepare or cleanup that fails, and a command that prints no line, add one such run too. repeat and warmup count executions; warm-up lines are not recorded; prepare and cleanup run once per execution. No wall_time or peak_memory is recorded: they belong to the process, not to one run. At most {MAX_LINES} lines per execution and {MAX_LINE_BYTES} bytes per line; past either, the output stops being read and one run that did not pass names the limit. Not with copies, a service of lifetime run, http or a prediction. With a service of lifetime cell, one service serves the cell's lines, and its peak memory is recorded on each."),
            },
            "observe": {
                "type": "array",
                "description": "Values read from the command's standard output, a JSON document of any shape (ADR dz8c). With them, the output is not read as a run. A run passes only when the command exits 0 in time, its output is JSON, every pointer finds a value of its entry's kind, and each entry with equals finds that value (ADR dz8c). Not without a command.",
                "items": {
                    "type": "object",
                    "required": ["name", "pointer"],
                    "additionalProperties": false,
                    "properties": {
                        "name": {
                            "type": "string", "pattern": name_pattern,
                            "description": "The recorded observation."
                        },
                        "pointer": {
                            "type": "string", "pattern": POINTER_PATTERN,
                            "description": "A JSON Pointer (RFC 6901) into the command's output, such as \"/memory/peak\"; \"\" is the whole output. Literal: no placeholders."
                        },
                        "kind": {
                            "enum": OBSERVE_KIND_NAMES,
                            "description": "number (default): a JSON number. flag: true or false. text: a string."
                        },
                        "unit": { "type": "string", "pattern": "\\S", "description": "The unit of a number. Required for a number; not for a flag or text." },
                        "better": { "enum": BETTER_NAMES, "description": "Which way a number is better. Default none. Not for a flag or text." },
                        "equals": {
                            "anyOf": [{ "type": "number" }, { "type": "boolean" }, { "type": "string" }],
                            "description": "The value the pointer must find for the run to pass: a number for a number, true or false for a flag, a string for text. Default: any value of the kind."
                        },
                    },
                    "if": { "required": ["kind"], "properties": { "kind": { "enum": ["flag", "text"] } } },
                    "then": { "not": { "anyOf": [{ "required": ["unit"] }, { "required": ["better"] }] } },
                    "else": { "required": ["unit"] },
                    "allOf": [
                        { "if": { "required": ["kind"], "properties": { "kind": { "const": "flag" } } },
                          "then": { "properties": { "equals": { "type": "boolean" } } } },
                        { "if": { "required": ["kind"], "properties": { "kind": { "const": "text" } } },
                          "then": { "properties": { "equals": { "type": "string" } } } },
                        { "if": { "not": { "required": ["kind"], "properties": { "kind": { "enum": ["flag", "text"] } } } },
                          "then": { "properties": { "equals": { "type": "number" } } } },
                    ],
                },
            },
            "group": { "type": "string", "pattern": group_pattern, "description": "An explicit template overrides the default group. Join grid values with `_` or use the measurement name when there are no parameters." },
            "setup": {
                "type": "array", "minItems": 1, "items": { "type": "string", "pattern": NO_PLACEHOLDER_PATTERN },
                "description": "A command run once, before the first run, and not timed (ADR yufv). No placeholders. A setup that fails stops the spec with setup_failed."
            },
            "prepare": {
                "type": "array", "minItems": 1, "items": { "type": "string" },
                "description": "A command run before every run, warm-up runs included, and not timed (ADR yufv). Placeholders as in command. One that fails makes its run not pass."
            },
            "cleanup": {
                "type": "array", "minItems": 1, "items": { "type": "string" },
                "description": "A command run after every run, completed or not, and not timed (ADR yufv). Placeholders as in command. One that fails makes its run not completed."
            },
            "env": {
                "type": "object", "additionalProperties": { "type": "string" },
                "propertyNames": { "pattern": ENV_NAME_PATTERN },
                "description": "Variables given to the command, prepare and cleanup (ADR yufv). Values may hold placeholders. A cell's env wins.",
            },
            "cell": {
                "type": "array", "minItems": 1,
                "description": "Named variants (ADR yufv): each name is a value of the parameter `cell`, usable as {cell} and in the default group; with a grid, crossed with it. A cell may have its own command, env, prepare and conditions. Names are unique; a grid parameter named cell is not allowed with them.",
                "items": {
                    "type": "object", "required": ["name"], "additionalProperties": false,
                    "properties": {
                        "name": { "type": "string", "pattern": name_pattern },
                        "command": { "type": "array", "minItems": 1, "items": { "type": "string" }, "description": "The cell's command, in place of the spec's." },
                        "env": { "type": "object", "additionalProperties": { "type": "string" }, "propertyNames": { "pattern": ENV_NAME_PATTERN } },
                        "prepare": { "type": "array", "minItems": 1, "items": { "type": "string" }, "description": "The cell's prepare, in place of the spec's." },
                        "conditions": { "type": "object", "additionalProperties": { "type": "string" }, "propertyNames": { "pattern": name_pattern } },
                    },
                },
            },
            "order": {
                "enum": ORDER_NAMES,
                "description": "cells (default): every run of a cell, then the next. interleaved: round after round, each round every cell once. shuffled: as interleaved, each round in an order drawn from the seed (ADR yufv). Recorded as the condition order. Not interleaved or shuffled with a service of lifetime cell."
            },
            "seed": { "type": "integer", "minimum": 0, "description": "The seed of a shuffled order; without it the runner draws one. Recorded as the condition order_seed. Only with order = \"shuffled\"." },
            "conditions_from": {
                "type": "object", "propertyNames": { "pattern": name_pattern },
                "additionalProperties": { "type": "array", "minItems": 1, "items": { "type": "string", "pattern": NO_PLACEHOLDER_PATTERN } },
                "description": "Conditions read once at the start (ADR yufv): each command's standard output, trimmed, is the value of the condition of its name. No placeholders. One that fails stops the spec with setup_failed.",
            },
            "digests": {
                "type": "object", "propertyNames": { "pattern": digest_name_pattern },
                "additionalProperties": { "type": "string", "minLength": 1 },
                "description": "Files whose SHA-256 is read at the start (ADR yufv): the condition NAME_sha256 for each. A file that cannot be read stops the spec with setup_failed.",
            },
            "conditions": {
                "type": "object", "additionalProperties": { "type": "string" },
                "propertyNames": { "pattern": name_pattern },
                "description": "Facts that hold for every run.",
            },
            "grid": {
                "type": "object",
                "propertyNames": { "pattern": name_pattern },
                "properties": {
                    COPIES: {
                        "type": "array", "minItems": 1, "items": { "type": "integer", "minimum": 1, "maximum": MAX_COPIES },
                        "description": "A grid parameter named copies sets the copies of each cell, as the spec's copies does (ADR dz8c)."
                    },
                },
                "additionalProperties": { "type": "array", "minItems": 1, "items": scalar },
                "description": format!("The parameters. The runner runs every combination; at most {MAX_CELLS} cells."),
            },
        },
    })
}
