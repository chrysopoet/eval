//! The JSON Schema of every `--json` output and of the run input, as `ledgerbook schema` prints
//! them. The input schema comes from `ledgerbook-json`, next to the parser it describes. The output
//! schemas are written here, next to the printers they describe, and the tests check real output
//! against them.

use ledgerbook_json::{input_schema, DIRECTIONS};
use ledgerbook_runner::{COMBINED, RECORDED};
use serde_json::{json, Value as Json};

use crate::error::CODES;

/// The whole document: the run input, the shared definitions, and one schema per output.
pub fn document() -> Json {
    json!({
        "$schema": "https://json-schema.org/draft/2020-12/schema",
        "title": "ledgerbook JSON interface",
        "description": "Every --json output, the run input and the spec. Each output schema lives under outputs; its definitions are in $defs. observations lists what a spec run records with every run.",
        "input": input_schema(),
        "spec": ledgerbook_spec::schema(),
        "observations": observations(),
        "$defs": definitions(),
        "outputs": {
            "record": { "$ref": "#/$defs/recorded" },
            "run": { "$ref": "#/$defs/recorded" },
            "show": { "$ref": "#/$defs/run" },
            "list": { "type": "object", "required": ["runs", "truncated"], "additionalProperties": false,
                "properties": {
                    "runs": { "type": "array", "items": { "$ref": "#/$defs/run" } },
                    "truncated": { "type": "boolean", "description": "True when more runs matched than are listed: the oldest were left out. Pass --limit or --all." },
                } },
            "summary": { "type": "object", "required": ["observation", "groups"], "additionalProperties": false,
                "properties": {
                    "observation": { "type": "string" },
                    "groups": { "type": "array", "items": { "$ref": "#/$defs/group" } },
                } },
            "compare": { "type": "object", "required": ["observation", "a", "b", "difference", "within_spread", "better", "signed_difference"],
                "additionalProperties": false,
                "properties": {
                    "observation": { "type": "string" },
                    "a": { "$ref": "#/$defs/group" },
                    "b": { "$ref": "#/$defs/group" },
                    "difference": { "type": "number", "description": "The median of b minus the median of a: of the numbers, or of the errors for a predicted observation." },
                    "within_spread": { "type": "boolean" },
                    "better": { "type": ["string", "null"], "description": "The group that is better, or null when no direction is set or the spreads overlap. For a predicted observation, the group with the lower error." },
                    "signed_difference": { "type": ["number", "null"], "description": "For a predicted observation: the median of the signed error of b minus that of a. It never decides `better`. Null for numbers." },
                } },
            "spec_check": { "$ref": "#/$defs/spec_checked" },
            "spec_run": { "$ref": "#/$defs/spec_run" },
            "error": { "$ref": "#/$defs/error" },
        },
    })
}

/// What `spec run` records with every run, from the runner's own table, so it cannot drift.
fn observations() -> Json {
    let recorded: Vec<Json> = RECORDED
        .iter()
        .map(|r| {
            json!({
                "name": r.name,
                "kind": r.kind,
                "unit": r.unit,
                "better": r.better,
                "recorded": r.when,
                "os": r.os,
                "copies": r.copies.name(),
            })
        })
        .collect();
    let combined: Vec<Json> = COMBINED
        .iter()
        .map(|c| json!({ "suffix": c.suffix, "recorded": c.when }))
        .collect();
    json!({
        "description": "What `spec run` records with every run, besides what the command prints or its [[observe]] entries read. Read one back with `summary` or `compare`, as --observation NAME. A command may not use these names. os, when not null, is the only operating system an observation is recorded on. copies says whether it is recorded by a spec with copies (with), by one without (without), or by both. With copies, combined lists how each number that every passing copy gave, in one unit, is recorded: as NAME followed by the suffix, in that unit and with that direction; a copy's flags, texts and other numbers are not recorded, and a command may not use a name whose combined name is one of these.",
        "recorded": recorded,
        "combined": combined,
    })
}

fn definitions() -> Json {
    let nullable = |schema: Json| json!({ "anyOf": [{ "type": "null" }, schema] });
    let direction = json!({ "enum": DIRECTIONS });
    json!({
        "spec_checked": { "type": "object", "required": ["measurement", "warmup", "repeat", "recorded_runs", "cells"],
            "additionalProperties": false,
            "properties": {
                "measurement": { "type": "string" },
                "warmup": { "type": "integer" },
                "repeat": { "type": "integer" },
                "recorded_runs": { "type": "integer" },
                "cells": { "type": "array", "items": { "type": "object", "required": ["params", "group", "command", "service", "copies", "predictions"],
                    "additionalProperties": false,
                    "properties": {
                        "params": { "type": "object", "additionalProperties": { "type": "string" } },
                        "group": nullable(json!({ "type": "string" })),
                        "command": nullable(json!({ "type": "array", "items": { "type": "string" } })),
                        "service": nullable(json!({ "type": "array", "items": { "type": "string" } })),
                        "copies": nullable(json!({ "type": "integer", "minimum": 1, "description": "How many copies of the command each run of the cell starts at once; null without copies." })),
                        "predictions": { "type": "object", "description": "Each prediction's predictor, by its name.",
                            "additionalProperties": { "type": "array", "items": { "type": "string" } } },
                    } } },
            } },
        "spec_run": { "type": "object", "required": ["runs", "passed", "not_passed"], "additionalProperties": false,
            "properties": {
                "runs": { "type": "array", "items": { "type": "object", "required": ["id", "cell", "passed"],
                    "additionalProperties": false,
                    "properties": { "id": { "type": "integer" }, "cell": { "type": "integer" }, "passed": { "type": "boolean" } } } },
                "passed": { "type": "integer" },
                "not_passed": { "type": "integer" },
            } },
        "recorded": { "type": "object", "required": ["id"], "additionalProperties": false,
            "properties": { "id": { "type": "integer" } } },
        "observation": {
            "description": "A stored observation. Numbers always carry their direction.",
            "oneOf": [
                { "type": "object", "required": ["name", "kind", "value", "unit", "better"], "additionalProperties": false,
                  "properties": { "name": { "type": "string" }, "kind": { "const": "number" }, "value": { "type": "number" },
                                  "unit": { "type": "string" }, "better": direction } },
                { "type": "object", "required": ["name", "kind", "value"], "additionalProperties": false,
                  "properties": { "name": { "type": "string" }, "kind": { "const": "flag" }, "value": { "type": "boolean" } } },
                { "type": "object", "required": ["name", "kind", "value"], "additionalProperties": false,
                  "properties": { "name": { "type": "string" }, "kind": { "const": "text" }, "value": { "type": "string" } } },
                { "type": "object", "required": ["name", "kind", "predicted", "measured", "unit"], "additionalProperties": false,
                  "properties": { "name": { "type": "string" }, "kind": { "const": "predicted" }, "predicted": { "type": "number" },
                                  "measured": { "type": "number" }, "unit": { "type": "string" } } },
            ] },
        "run": { "type": "object", "required": ["id", "measurement", "group", "recorded_at_ms", "conditions", "observations"],
            "additionalProperties": false,
            "properties": {
                "id": { "type": "integer" },
                "measurement": { "type": "string" },
                "group": nullable(json!({ "type": "string" })),
                "recorded_at_ms": { "type": "integer" },
                "conditions": { "type": "object", "additionalProperties": { "type": "string" } },
                "observations": { "type": "array", "items": { "$ref": "#/$defs/observation" } },
            } },
        "error_spread": { "type": "object", "required": ["min", "median", "max"], "additionalProperties": false,
            "properties": { "min": { "type": "number" }, "median": { "type": "number" }, "max": { "type": "number" } } },
        "group": { "type": "object", "required": ["group", "runs", "not_passed", "number", "flags", "predicted"], "additionalProperties": false,
            "properties": {
                "group": { "type": "string" },
                "runs": { "type": "integer", "description": "How many runs the group has, the ones left out included." },
                "not_passed": { "type": "integer", "description": "How many runs were left out because they failed (the observation `passed` is false); 0 when none, and with --include-failed. The figures below count the other runs. The observation `passed` is always read over every run. A group whose every run was left out has null figures." },
                "number": nullable(json!({ "type": "object", "required": ["unit", "better", "count", "min", "median", "max"],
                    "additionalProperties": false,
                    "properties": { "unit": { "type": "string" }, "better": direction, "count": { "type": "integer" },
                                    "min": { "type": "number" }, "median": { "type": "number" }, "max": { "type": "number" } } })),
                "flags": nullable(json!({ "type": "object", "required": ["passed", "total"], "additionalProperties": false,
                    "properties": { "passed": { "type": "integer" }, "total": { "type": "integer" } } })),
                "predicted": nullable(json!({ "type": "object", "required": ["unit", "count", "error", "signed_error"],
                    "additionalProperties": false,
                    "description": "For a predicted observation. Both errors are in percent of the predicted number.",
                    "properties": {
                        "unit": { "type": "string" },
                        "count": { "type": "integer" },
                        "error": { "$ref": "#/$defs/error_spread", "description": "|measured - predicted| / |predicted| * 100. Lower is better." },
                        "signed_error": { "$ref": "#/$defs/error_spread", "description": "(measured - predicted) / |predicted| * 100: positive when the measured number is higher than the predicted one." },
                    } })),
            } },
        "error": { "type": "object", "required": ["error"], "additionalProperties": false,
            "properties": { "error": { "type": "object", "required": ["code", "message"], "additionalProperties": false,
                "properties": {
                    "code": { "enum": CODES, "description": "Stable. Scripts match this, never the message." },
                    "message": { "type": "string", "description": "For people; its wording may change." },
                } } } },
    })
}
