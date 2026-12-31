//! The JSON Schema of every `--json` output and of every input, as `poet-eval schema` prints
//! them. The input schemas come from `poet-eval-json` and `poet-eval-spec`, next to the parsers
//! they describe. The output
//! schemas are written here, next to the printers they describe, and the tests check real output
//! against them.

use poet_eval_json::{input_schema, DIRECTIONS, KINDS};
use poet_eval_runner::{COMBINED, RECORDED};
use serde_json::{json, Value as Json};

use crate::error::CODES;
use crate::jobs::JOB_STATES;
use crate::render::{COMPARE_KINDS, MUTATION_OPERATIONS, RULE_NAMES, SPEC_OUTPUTS, STORE_SOURCES};
use crate::verdict::{DECISION_ACCEPTANCES, DECISION_METHODS, DECISION_REASONS};

fn commands() -> Json {
    use clap::CommandFactory;
    fn add(result: &mut Json, parent: &clap::Command, prefix: &str) {
        for command in parent.get_subcommands().filter(|c| c.get_name() != "help") {
            let name = format!("{prefix}{}", command.get_name());
            if command.has_subcommands() {
                add(result, command, &format!("{name} "));
                continue;
            }
            let args:Vec<_>=command.get_arguments().filter(|a|!a.is_hide_set() && !matches!(a.get_id().as_str(),"help"|"version")).map(|arg|{
                let id=arg.get_id().as_str();
                let kind=if !arg.get_action().takes_values(){"boolean"}else{match id{
                    "db"|"file"|"expect"|"backup"=>"path","ids"|"id"|"limit"|"max_scan_rows"|"runs"|"warmup"=>"integer","tolerance"=>"percent",_=>"string"
                }};
                let conflicts:Vec<_>=command.get_arg_conflicts_with(arg).iter().filter(|a|!a.is_hide_set()).map(|a|a.get_id().to_string()).collect();
                json!({"id":id,"flag":arg.get_long().map(|s|format!("--{s}")),"type":kind,"required":arg.is_required_set(),
                    "repeatable":matches!(arg.get_action(),clap::ArgAction::Append),
                    "conflicts":conflicts,"help":arg.get_help().map(ToString::to_string)})
            }).collect();
            let constraints: &[&str] = match name.as_str() {
                "compare" => &[
                    "distinct --a and --b",
                    "--tolerance requires --require-not-worse",
                    "--pair-coverage requires --pair-by",
                ],
                "summary" => &["--expect-group requires --require-coverage"],
                "rm" | "tag" => &["IDs or --batch required", "--measurement applies to both"],
                _ => &[],
            };
            let outputs = match name.as_str() {
                "quick" => vec!["compare"],
                "compare" => vec!["compare", "compare_paired", "compare_paired_coverage"],
                "spec run" => vec!["spec_run", "spec_run_background"],
                "tag" => vec!["tag", "mutation_preview"],
                "rm" => vec!["rm", "mutation_preview"],
                "status" => vec!["status", "status_job"],
                "schema" => vec!["document"],
                "spec check" => vec!["spec_check"],
                "measurement list" => vec!["measurement_list"],
                _ => vec![name.as_str()],
            };
            result[&name] = json!({"arguments":args,"constraints":constraints,"outputs":outputs,
                "effect":command.get_about().map(ToString::to_string),
                "writes":matches!(name.as_str(),"run"|"record"|"spec run"|"rm"|"tag"|"migrate"),
                "prompt":if name=="rm"{Some("Type the count on a terminal or pass --yes. Dry runs skip confirmation.")}else{None}});
        }
    }
    let mut root = crate::Cli::command();
    root.build();
    let mut result = json!({});
    add(&mut result, &root, "");
    result
}

/// The whole document: one schema per input, the shared definitions, one schema per output, and
/// the observations a spec run records.
pub fn document() -> Json {
    let nullable = |schema: Json| json!({ "anyOf": [{ "type": "null" }, schema] });
    let mut document = json!({
        "$schema": "https://json-schema.org/draft/2020-12/schema",
        "title": "poet-eval JSON interface",
        "description": "Every input and every --json output. input.run is the run that record reads and that the command of run prints; input.spec is the spec that spec check and spec run read; each is complete in itself. Each output schema lives under outputs, by command; its definitions are in $defs. observations lists what a spec run records with every run.",
        "input": {
            "run": input_schema(),
            "spec": poet_eval_spec::schema(),
        },
        "observations": observations(),
        "$defs": definitions(),
        "outputs": {
            "store":{"type":"object","additionalProperties":false,"required":["source","workspace","path","exists"],
                "properties":{"source":{"enum":STORE_SOURCES},"workspace":{"type":["string","null"]},"path":{"type":"string"},"exists":{"type":"boolean"}}},
            "migrate":{"type":"object","additionalProperties":false,
                "required":["dry_run","store","from_version","to_version","needs_migration","migrated","backup","runs","tags","raw_rows"],
                "properties":{
                    "dry_run":{"type":"boolean"},
                    "store":{"type":"string"},
                    "from_version":{"type":"integer"},
                    "to_version":{"type":"integer"},
                    "needs_migration":{"type":"boolean"},
                    "migrated":{"type":"boolean"},
                    "backup":{"type":["string","null"]},
                    "runs":{"type":"integer","minimum":0},
                    "tags":{"type":"integer","minimum":0},
                    "condition_sets":{"type":"integer","minimum":0},
                    "batches":{"type":"integer","minimum":0},
                    "raw_rows":{"type":"integer","minimum":0},
                }},
            "record": { "$ref": "#/$defs/recorded" },
            "run": { "$ref": "#/$defs/recorded" },
            "show": { "$ref": "#/$defs/run" },
            "list": { "type": "object", "required": ["runs", "truncated", "scanned", "matched"], "additionalProperties": false,
                "properties": {
                    "runs": { "type": "array", "items": { "$ref": "#/$defs/run" } },
                    "truncated": { "type": "boolean", "description": "True when more runs matched than are listed: the oldest were left out. Pass --limit or --all." },
                    "scanned": { "type": "integer", "minimum": 0, "description": "Candidate rows examined by the store before client-side condition filtering." },
                    "matched": { "type": "integer", "minimum": 0, "description": "Matching runs returned in this listing." },
                } },
            "summary": { "type": "object", "required": ["measurement", "summaries", "required"], "additionalProperties": false,
                "description": "One entry per observation: the one --observation names, or every observation of the measurement's runs, text included, in the order they first appear.",
                "properties": {
                    "measurement": { "type": "string" },
                    "required": required_summary(),
                    "summaries": { "type": "array", "items": { "type": "object", "required": ["observation", "groups"], "additionalProperties": false,
                        "properties": {
                            "observation": { "type": "string" },
                            "groups": { "type": "array", "items": { "$ref": "#/$defs/group" } },
                        } } },
                } },
            "measurement_list": measurement_list(),
            "compare": { "type": "object", "required": ["observation", "a", "b", "kind", "difference", "within_spread", "better", "signed_difference", "rate_a", "rate_b", "p_value", "larger", "required"],
                "additionalProperties": false,
                "description": "Numbers and predictions are compared by their medians and the Mann-Whitney rank test, two-sided, with the ranges of the groups as a second rule for groups too small for it (ADR j3at); flags by their counts, with Fisher's exact test, two-sided, which takes each run as independent (ADR dz8c). The fields of the other kind are null.",
                "properties": {
                    "observation": { "type": "string" },
                    "a": { "$ref": "#/$defs/group" },
                    "b": { "$ref": "#/$defs/group" },
                    "kind": { "enum": COMPARE_KINDS, "description": "What the groups hold: numbers, predictions, or flags." },
                    "difference": { "type": "number", "description": "b minus a: the difference of the medians of the numbers, or of the errors for a predicted observation; for flags, of the shares of true, in percentage points." },
                    "within_spread": { "type": ["boolean", "null"], "description": "Whether the difference may be noise: for numbers and predictions, p_value is above 0.05 and the ranges of the two groups overlap. Null for flags." },
                    "better": { "type": ["string", "null"], "description": "The group that is better, or null when no direction is set or the difference is within the noise. For a predicted observation, the group with the lower error. Null for flags." },
                    "signed_difference": { "type": ["number", "null"], "description": "For a predicted observation: the median of the signed error of b minus that of a. It never decides `better`. Null otherwise." },
                    "rate_a": { "type": ["number", "null"], "description": "For flags: the share of a's runs whose flag is true, in percent. The counts are in a.flags." },
                    "rate_b": { "type": ["number", "null"], "description": "For flags: the same for b." },
                    "p_value": { "type": ["number", "null"], "minimum": 0, "maximum": 1, "description": "For numbers and predictions: the chance, if both groups came from one distribution, of ranks as far apart as these or farther, by the Mann-Whitney rank test, two-sided. For flags: the chance, if both groups shared one rate, of a split as uneven as this one or more, by Fisher's exact test, two-sided." },
                    "larger": { "type": ["string", "null"], "description": "For flags: the group with the larger share of true when p_value is at most 0.05; null when it is above, within the noise." },
                    "required": required_verdict(),
                } },
            "compare_paired": { "type": "object", "required": ["observation", "paired_by", "a", "b", "pairs", "median_difference", "p_value", "within_noise", "better", "required"],
                "additionalProperties": false,
                "description": "compare --pair-by KEY (ADR 3e7w): the runs of a and b with the same value of KEY are paired, and the differences of the pairs are tested by the signed-rank test, two-sided and exact. Numbers only. median_difference is b minus a. better is null when the difference is within the noise or the observation has no direction.",
                "properties": {
                    "observation": { "type": "string" },
                    "paired_by": { "type": "string", "description": "The condition the runs were paired by." },
                    "a": { "type": "string" },
                    "b": { "type": "string" },
                    "pairs": { "type": "integer", "minimum": 1 },
                    "median_difference": { "type": "number", "description": "The median of the differences of the pairs, b minus a." },
                    "p_value": { "type": "number", "minimum": 0, "maximum": 1 },
                    "within_noise": { "type": "boolean" },
                    "better": { "type": ["string", "null"] },
                    "required": required_verdict(),
                } },
            "report": { "type": "object", "required": ["observation", "baseline", "rows"], "additionalProperties": false,
                "description": "One row per group (ADR yufv): the group's summary as summary gives it, and against the baseline the difference of medians in percent of the baseline's median and whether it may be noise (within_spread, as compare says); null for the baseline, without a baseline, or without numbers. drifted: whether the earlier and later halves of the group's numbers, by time, differ beyond the noise; null with fewer than eight numbers, too few to tell. drift_percent: the later half's median minus the earlier half's, in percent of the earlier median; null when drifted is, or the earlier median is 0.",
                "properties": {
                    "observation": { "type": "string" },
                    "baseline": nullable(json!({ "type": "string" })),
                    "rows": { "type": "array", "items": { "type": "object", "required": ["group", "percent", "within_spread", "drifted", "drift_percent"], "additionalProperties": false,
                        "properties": {
                            "group": { "$ref": "#/$defs/group" },
                            "percent": nullable(json!({ "type": "number" })),
                            "within_spread": nullable(json!({ "type": "boolean" })),
                            "drifted": nullable(json!({ "type": "boolean" })),
                            "drift_percent": nullable(json!({ "type": "number" })),
                        } } },
                } },
            "tag": { "type": "object", "required": ["tag", "removed", "runs", "changed"], "additionalProperties": false,
                "properties": {
                    "tag": { "type": "string" },
                    "removed": { "type": "boolean", "description": "Whether the tag was taken off (--remove)." },
                    "runs": { "type": "integer", "description": "How many runs were named." },
                    "changed": { "type": "integer", "description": "On how many it was put, or from how many taken." },
                } },
            "rm": { "type": "object", "required": ["removed"], "additionalProperties": false,
                "properties": { "removed": { "type": "integer" } } },
            "spec_run_background": { "$ref": "#/$defs/job" },
            "status": { "type": "object", "required": ["jobs", "truncated"], "additionalProperties": false,
                "description": "Every job, newest first (at most ten unless --all is given); `status JOB` prints one job as status_job.",
                "properties": {
                    "jobs": { "type": "array", "items": { "$ref": "#/$defs/job" } },
                    "truncated": { "type": "boolean", "description": "True when older jobs were omitted; pass --all to list every job." }
                } },
            "status_job": { "$ref": "#/$defs/job" },
            "spec_check": { "$ref": "#/$defs/spec_checked" },
            "spec_run": { "$ref": "#/$defs/spec_run" },
            "error": { "$ref": "#/$defs/error" },
        },
    });
    document["$defs"]["spec_run"]["properties"]["progress_tail"] =
        json!({"type":"array","maxItems":16,"items":{"type":"string","maxLength":1024}});
    document["interface_version"] = json!(2);
    document["product_version"] = json!(env!("CARGO_PKG_VERSION"));
    document["commands"] = commands();
    document["exits"] = json!({"0":"success","1":"execution or storage failure","2":"usage or refusal","3":"requirement unmet, result on stdout","130":"interrupted","141":"closed stdout"});
    document["streams"] = json!({"stdout":"result","stderr":"error JSON on failure","progress":"stderr in text mode, spec_run.progress_tail in JSON","recovery":"error.recovery"});
    document["outputs"]["mutation_preview"] = json!({"type":"object","additionalProperties":false,
        "required":["operation","tag","store","batch","measurement","measurements","ids","count"],
        "properties":{"operation":{"enum":MUTATION_OPERATIONS},"tag":{"type":["string","null"]},"store":{"type":"string"},
            "batch":{"type":["string","null"]},"measurement":{"type":["string","null"]},"measurements":{"type":"array","items":{"type":"string"}},
            "ids":{"type":"array","uniqueItems":true,"items":{"type":"integer"}},"count":{"type":"integer"}}});
    let count = json!({"type": "integer", "minimum": 0});
    let exclusions = json!({
        "type": "object", "additionalProperties": false,
        "required": ["failed", "missing_key", "missing_observation", "unmatched_keys"],
        "properties": {
            "failed": count, "missing_key": count,
            "missing_observation": count, "unmatched_keys": count,
        },
    });
    let mut covered = document["outputs"]["compare_paired"].clone();
    covered["required"]
        .as_array_mut()
        .expect("paired fields")
        .push(json!("coverage"));
    covered["properties"]["coverage"] = json!({
        "description": "With --pair-coverage, exclusions count runs except unmatched_keys, which counts distinct cases.",
        "type": "object", "additionalProperties": false,
        "required": ["unit", "differing", "tied", "a", "b"],
        "properties": {
            "unit": {"type": "string"}, "differing": count, "tied": count,
            "a": exclusions, "b": exclusions,
        },
    });
    document["outputs"]["compare_paired_coverage"] = covered;
    let strings = json!({"type":"array","items":{"type":"string"}});
    let row = json!({"type":"object","additionalProperties":false,
        "required":["group","observation","selected","completed","failed","unreported","missing","usable"],
        "properties":{"group":{"type":"string"},"observation":{"type":"string"},"selected":count,
            "completed":count,"failed":count,"unreported":count,"missing":count,"usable":count}});
    let decision = json!({"type":"object","additionalProperties":false,
        "required":["a","b","method","unit","direction","n_a","n_b","effect","p_value","threshold","reason","winner","acceptance"],
        "properties":{"a":{"type":"string"},"b":{"type":"string"},"method":{"enum":DECISION_METHODS},"unit":{"type":"string"},
            "direction":{"enum":DIRECTIONS},"n_a":count,"n_b":count,"effect":{"type":"number"},
            "p_value":{"type":"number"},"threshold":{"type":"number"},"reason":{"enum":DECISION_REASONS},
            "winner":{"type":["string","null"]},"acceptance":{"anyOf":[{"type":"null"},{"enum":DECISION_ACCEPTANCES}]}}});
    document["$defs"]["selection"] = json!({
        "type":"object","additionalProperties":false,
        "required":["decisions","measurement","batch","group","conditions","without_tags","include_failed","scanned","matched","truncated","selected","groups","coverage","met","expected_groups","required_observations"],
        "properties":{"decisions":{"type":"array","items":decision},"measurement":{"type":"string"},"batch":{"type":["string","null"]},"group":{"type":["string","null"]},
            "conditions":{"type":"object","additionalProperties":{"type":"string"}},"without_tags":strings,
            "include_failed":{"type":"boolean"},"scanned":count,"matched":count,"truncated":{"type":"boolean"},"selected":count,"groups":strings,"coverage":{"type":"array","items":row},
            "met":{"type":["boolean","null"]},"expected_groups":strings,"required_observations":strings}
    });
    for name in [
        "summary",
        "report",
        "compare",
        "compare_paired",
        "compare_paired_coverage",
    ] {
        document["outputs"][name]["properties"]["selection"] = json!({"$ref":"#/$defs/selection"});
    }
    document
}

/// The `required` field of a comparison (ADR j3at): what `--require-better` asked for, or null.
fn required_verdict() -> Json {
    json!({
        "type": ["object", "null"],
        "description": "What --require-better or --require-not-worse asked for: null when neither was given.",
        "required": ["group", "rule", "met", "tolerance_percent"],
        "additionalProperties": false,
        "properties": {
            "group": { "type": "string", "description": "The group the rule is about: for better, the one the verdict was to name (for numbers and predictions the better side, for flags the side with the larger share of true); for not_worse, the one the verdict must not name the other side better than." },
            "rule": { "enum": RULE_NAMES, "description": "What was required: the verdict names the group as better, or does not name the other group as better." },
            "met": { "type": "boolean", "description": "Whether the verdict held the rule. When false the exit code is 3." },
            "tolerance_percent": { "type": ["number", "null"], "exclusiveMinimum": 0, "description": "--tolerance, with not_worse (ADR 2etn): the group may be worse than the other by at most this percent of the other's median. Null when not given." }
        }
    })
}

/// The `required` field of a summary: what --require-completed, --require-one-value (ADR j3at) and
/// --require-median-at-most (ADR 2etn) found, or null when none was given.
fn required_summary() -> Json {
    json!({
        "type": ["object", "null"],
        "description": "What --require-completed, --require-one-value and --require-median-at-most found: null when none was given. When one is not met the exit code is 3.",
        "required": ["completed", "one_value", "median_at_most"],
        "additionalProperties": false,
        "properties": {
            "completed": { "type": ["object", "null"], "description": "--require-completed: null when not given.",
                "required": ["met", "runs", "failed"], "additionalProperties": false,
                "properties": {
                    "met": { "type": "boolean", "description": "Whether at least one run was read and none failed." },
                    "runs": { "type": "integer", "minimum": 0, "description": "The runs read." },
                    "failed": { "type": "integer", "minimum": 0, "description": "The runs read whose completed is false." }
                } },
            "one_value": { "type": ["object", "null"], "description": "--require-one-value: null when not given.",
                "required": ["observation", "met", "runs", "values"], "additionalProperties": false,
                "properties": {
                    "observation": { "type": "string" },
                    "met": { "type": "boolean", "description": "Whether at least one run carries it and every one gave the same value." },
                    "runs": { "type": "integer", "minimum": 0, "description": "The runs read that carry it." },
                    "values": { "type": "integer", "minimum": 0, "description": "The distinct values they gave." }
                } },
            "median_at_most": {
                "description": "--require-median-at-most (ADR 2etn): null when not given, one check object when given once, or an array of check objects when repeated.",
                "anyOf": [
                    { "type": "null" },
                    { "type": "object", "required": ["observation", "bound", "met", "groups", "over"], "additionalProperties": false,
                      "properties": {
                          "observation": { "type": "string" },
                          "bound": { "type": "number", "description": "The bound, in the observation's unit." },
                          "met": { "type": "boolean", "description": "Whether at least one group has numbers of it and no group's median is over the bound." },
                          "groups": { "type": "integer", "minimum": 0, "description": "The groups read that have numbers of it." },
                          "over": { "type": "array", "items": { "type": "string" }, "description": "The groups whose median is over the bound." }
                      } },
                    { "type": "array", "minItems": 2,
                      "items": { "type": "object", "required": ["observation", "bound", "met", "groups", "over"], "additionalProperties": false,
                          "properties": {
                              "observation": { "type": "string" },
                              "bound": { "type": "number", "description": "The bound, in the observation's unit." },
                              "met": { "type": "boolean", "description": "Whether at least one group has numbers of it and no group's median is over the bound." },
                              "groups": { "type": "integer", "minimum": 0, "description": "The groups read that have numbers of it." },
                              "over": { "type": "array", "items": { "type": "string" }, "description": "The groups whose median is over the bound." }
                          } } }
                ]
            }
        }
    })
}

/// The output of `measurement list` (ADR yufv).
fn measurement_list() -> Json {
    let nullable = |schema: Json| json!({ "anyOf": [{ "type": "null" }, schema] });
    json!({ "type": "object", "required": ["measurements"], "additionalProperties": false,
                "description": "What the store holds, one entry per measurement of the runs that match, sorted by name. Its names are the ones summary, compare and report take.",
                "properties": {
                    "measurements": { "type": "array", "items": { "type": "object",
                        "required": ["measurement", "runs", "first_recorded_ms", "last_recorded_ms", "groups", "batches", "last_batch", "observations"],
                        "additionalProperties": false,
                        "properties": {
                            "measurement": { "type": "string" },
                            "runs": { "type": "integer" },
                            "first_recorded_ms": { "type": "integer", "description": "When the first run was recorded, in milliseconds since 1970 (UTC)." },
                            "last_recorded_ms": { "type": "integer", "description": "When the last run was recorded." },
                            "groups": { "type": "array", "items": { "type": "string" }, "description": "Sorted. Runs with no group are in none." },
                            "batches": { "type": "integer", "description": "How many batches the runs belong to." },
                            "last_batch": nullable(json!({ "type": "string", "description": "The batch --batch last selects." })),
                            "batch_details": { "type":"array", "description":"Each matching batch by ID, omitted with --compact.",
                                "items":{"type":"object","additionalProperties":false,"required":["id","first_recorded_ms","runs"],
                                "properties":{"id":{"type":"string"},"first_recorded_ms":{"type":"integer"},"runs":{"type":"integer","minimum":1}}}},
                            "observations": { "type": "array", "description": "In the order they first appear. A name recorded as two kinds, or with two units or directions, is listed once for each.",
                                "items": { "type": "object", "required": ["name", "kind", "unit", "better", "runs"], "additionalProperties": false,
                                    "properties": {
                                        "name": { "type": "string" },
                                        "kind": { "enum": KINDS },
                                        "unit": nullable(json!({ "type": "string", "description": "For a number or a prediction." })),
                                        "better": nullable(json!({ "enum": DIRECTIONS, "description": "For a number." })),
                                        "runs": { "type": "integer", "description": "How many runs carry it with this kind, unit and direction." },
                                    } } },
                        } } },
                } })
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
        "spec_checked": { "type": "object", "required": ["measurement", "warmup", "repeat", "output", "execution", "recorded_runs", "cells"],
            "additionalProperties": false,
            "properties": {
                "measurement": { "type": "string" },
                "warmup": { "type": "integer" },
                "repeat": { "type": "integer" },
                "output": { "enum": SPEC_OUTPUTS, "description": "What the command prints: one run (one), one run per line (lines), or discarded output with only runner measurements recorded (none) (ADR dz8c)." },
                "execution":{"type":"object","additionalProperties":false,
                    "required":["working_directory","spec_sha256","order","timeout_ms","warmups","recorded_executions","setup_once","service","http","group_matches"],
                    "properties":{"working_directory":{"type":"string"},"spec_sha256":{"type":"string"},"order":{"type":"string"},
                    "timeout_ms":{"type":"integer"},"warmups":{"type":"integer"},"recorded_executions":{"type":"integer"},
                    "setup_once":{"type":"boolean"},"service":{"type":["string","null"]},"http":{"type":"boolean"},
                    "group_matches":{"type":"object","additionalProperties":{"type":"integer"}}}},
                "recorded_runs": { "type": ["integer", "null"], "description": "repeat times the number of cells. Null with output lines, where it is the number of lines the command prints." },
                "cells": { "type": "array", "items": { "type": "object", "required": ["cell", "params", "group", "command", "service", "copies", "predictions", "prepare", "cleanup", "env"],
                    "additionalProperties": false,
                    "properties": {
                        "cell": { "type": "integer", "minimum": 1, "description": "The cell's position in the spec's grid, as spec run records it in each run's cell. With --cell, the cells that are left keep their positions." },
                        "params": { "type": "object", "additionalProperties": { "type": "string" } },
                        "group": nullable(json!({ "type": "string" })),
                        "command": nullable(json!({ "type": "array", "items": { "type": "string" }, "description": "Program and arguments; arguments after index 0 are shown as <redacted>." })),
                        "service": nullable(json!({ "type": "array", "items": { "type": "string" }, "description": "Service program and arguments; arguments after index 0 are shown as <redacted>." })),
                        "copies": nullable(json!({ "type": "integer", "minimum": 1, "description": "How many copies of the command each run of the cell starts at once; null without copies." })),
                        "predictions": { "type": "object", "description": "Each prediction's predictor, by its name; arguments after index 0 are shown as <redacted>.",
                            "additionalProperties": { "type": "array", "items": { "type": "string" } } },
                        "prepare": nullable(json!({ "type": "array", "items": { "type": "string" }, "description": "The untimed step before each run (ADR yufv); arguments after index 0 are shown as <redacted>." })),
                        "cleanup": nullable(json!({ "type": "array", "items": { "type": "string" }, "description": "The untimed step after each run (ADR yufv); arguments after index 0 are shown as <redacted>." })),
                        "env": { "type": "object", "additionalProperties": { "type": "string" }, "description": "The variables of the cell's command and steps; values are shown as <redacted>." },
                    } } },
            } },
        "spec_run": { "type": "object", "required": ["runs", "completed", "not_completed", "batch", "progress_tail"], "additionalProperties": false,
            "properties": {
                "runs": { "type": "array", "items": { "type": "object", "required": ["id", "cell", "completed"],
                    "additionalProperties": false,
                    "properties": { "id": { "type": "integer" }, "cell": { "type": "integer" }, "completed": { "type": "boolean" } } } },
                "completed": { "type": "integer" },
                "not_completed": { "type": "integer" },
                "batch": { "type": "string", "description": "The batch of these runs (ADR yufv), the condition batch of each; --batch selects them." },
            } },
        "job": { "type": "object", "required": ["id", "spec", "log", "started_ms", "state", "recovery", "exit", "last", "batch", "completed", "not_completed"], "additionalProperties": false,
            "description": "A job of `spec run --background` (ADR yufv).",
            "properties": {
                "id": { "type": "string" },
                "spec": { "type": "string", "description": "The spec file's path." },
                "log": { "type": "string", "description": "The file with the job's output." },
                "started_ms": { "type": "integer" },
                "state": { "enum": JOB_STATES, "description": "The worker lock proves current activity. Unknown indicates insufficient metadata." },
                "recovery":{"type":"string"},
                "exit": nullable(json!({ "type": "integer", "description": "The job's exit code, once finished." })),
                "last": nullable(json!({ "type": "string", "description": "The last line of its output." })),
                "batch": nullable(json!({ "type": "string", "description": "The batch of its runs, once the job has begun it; null for a job that wrote none." })),
                "completed": nullable(json!({ "type": "integer", "description": "The runs of its batch in the store that completed; null without a batch." })),
                "not_completed": nullable(json!({ "type": "integer", "description": "The runs of its batch in the store that did not complete; null without a batch." })),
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
        "run": { "type": "object", "required": ["id", "measurement", "group", "recorded_at_ms", "conditions", "observations", "tags"],
            "additionalProperties": false,
            "properties": {
                "id": { "type": "integer" },
                "measurement": { "type": "string" },
                "group": nullable(json!({ "type": "string" })),
                "recorded_at_ms": { "type": "integer" },
                "conditions": { "type": "object", "additionalProperties": { "type": "string" } },
                "observations": { "type": "array", "items": { "$ref": "#/$defs/observation" } },
                "tags": { "type": "array", "items": { "type": "string" }, "description": "The run's tags (ADR yufv), in order. Always present in list and show." },
            } },
        "error_spread": { "type": "object", "required": ["min", "median", "max"], "additionalProperties": false,
            "properties": { "min": { "type": "number" }, "median": { "type": "number" }, "max": { "type": "number" } } },
        "group": { "type": "object", "required": ["group", "runs", "not_completed", "number", "flags", "texts", "predicted"], "additionalProperties": false,
            "properties": {
                "group": { "type": "string" },
                "runs": { "type": "integer", "description": "How many runs the group has, the ones left out included." },
                "not_completed": { "type": "integer", "description": "How many runs were left out because they failed (the observation `completed` is false); 0 when none, and with --include-failed. The figures below count the other runs. The observation `completed` is always read over every run. A group whose every run was left out has null figures." },
                "number": nullable(json!({ "type": "object", "required": ["unit", "better", "count", "min", "median", "max"],
                    "additionalProperties": false,
                    "properties": { "unit": { "type": "string" }, "better": direction, "count": { "type": "integer" },
                                    "min": { "type": "number" }, "median": { "type": "number" }, "max": { "type": "number" } } })),
                "flags": nullable(json!({ "type": "object", "required": ["completed", "total"], "additionalProperties": false,
                    "properties": { "completed": { "type": "integer" }, "total": { "type": "integer" } } })),
                "texts": nullable(json!({ "type": "object", "required": ["total", "values"], "additionalProperties": false,
                    "description": "For a text observation (ADR j3at): how many runs gave a text, and every distinct text with the runs that gave it, the largest count first, then by text.",
                    "properties": {
                        "total": { "type": "integer" },
                        "values": { "type": "array", "items": { "type": "object", "required": ["value", "count"], "additionalProperties": false,
                            "properties": { "value": { "type": "string" }, "count": { "type": "integer", "minimum": 1 } } } },
                    } })),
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
            "properties": { "error": { "type": "object", "required": ["code", "message", "recovery"], "additionalProperties": false,
                "properties": {
                    "code": { "enum": CODES, "description": "Stable. Scripts match this, never the message." },
                    "message": { "type": "string", "description": "For people; its wording may change." },
                    "batch": {"type":"string","description":"The absent batch identifier."},
                    "recovery":{"type":"string"},
                    "workspaces":{"type":"array","description":"Registered workspaces holding this batch, only on a local miss.",
                        "items":{"type":"object","additionalProperties":false,"required":["name","folder"],
                            "properties":{"name":{"type":"string"},"folder":{"type":"string"}}}},
                    "known": { "type": "array", "items": { "type": "string" }, "description": "For unknown_measurement, unknown_observation, no_such_group, no_such_cell, and spec_placeholder only: the names that are there, sorted, to choose from." },
                } } } },
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::CommandFactory;

    #[test]
    fn schema_has_zero_drift_against_clap_and_shared_enum_tables() {
        let doc = document();

        // Every leaf clap subcommand appears in schema.commands with matching visible long flags.
        let mut root = crate::Cli::command();
        root.build();
        let mut expected_cmds = std::collections::BTreeMap::<String, Vec<String>>::new();
        fn collect(
            out: &mut std::collections::BTreeMap<String, Vec<String>>,
            parent: &clap::Command,
            prefix: &str,
        ) {
            for sub in parent.get_subcommands().filter(|c| c.get_name() != "help") {
                let name = format!("{prefix}{}", sub.get_name());
                if sub.has_subcommands() {
                    collect(out, sub, &format!("{name} "));
                    continue;
                }
                let flags = sub
                    .get_arguments()
                    .filter(|a| {
                        !a.is_hide_set() && !matches!(a.get_id().as_str(), "help" | "version")
                    })
                    .filter_map(|a| a.get_long().map(|s| format!("--{s}")))
                    .collect();
                out.insert(name, flags);
            }
        }
        collect(&mut expected_cmds, &root, "");

        let schema_cmds = doc["commands"].as_object().unwrap();
        assert_eq!(schema_cmds.len(), expected_cmds.len());
        for (name, expected_flags) in expected_cmds {
            let entry = schema_cmds
                .get(&name)
                .unwrap_or_else(|| panic!("missing command '{name}' in schema"));
            let actual_flags: Vec<String> = entry["arguments"]
                .as_array()
                .unwrap()
                .iter()
                .filter_map(|a| a["flag"].as_str().map(str::to_string))
                .collect();
            assert_eq!(actual_flags, expected_flags, "flag drift in '{name}'");
        }

        // Every closed enum in schema matches its shared constant table.
        assert_eq!(
            doc["$defs"]["error"]["properties"]["error"]["properties"]["code"]["enum"],
            json!(CODES)
        );
        assert_eq!(
            doc["$defs"]["job"]["properties"]["state"]["enum"],
            json!(JOB_STATES)
        );
        assert_eq!(
            doc["$defs"]["spec_checked"]["properties"]["output"]["enum"],
            json!(SPEC_OUTPUTS)
        );
        assert_eq!(
            doc["outputs"]["store"]["properties"]["source"]["enum"],
            json!(STORE_SOURCES)
        );
        assert_eq!(
            doc["outputs"]["compare"]["properties"]["kind"]["enum"],
            json!(COMPARE_KINDS)
        );
        assert_eq!(
            doc["outputs"]["compare"]["properties"]["required"]["properties"]["rule"]["enum"],
            json!(RULE_NAMES)
        );
        assert_eq!(
            doc["outputs"]["mutation_preview"]["properties"]["operation"]["enum"],
            json!(MUTATION_OPERATIONS)
        );
        let decision = &doc["$defs"]["selection"]["properties"]["decisions"]["items"]["properties"];
        assert_eq!(decision["method"]["enum"], json!(DECISION_METHODS));
        assert_eq!(decision["reason"]["enum"], json!(DECISION_REASONS));
        assert_eq!(
            decision["acceptance"]["anyOf"][1]["enum"],
            json!(DECISION_ACCEPTANCES)
        );
        assert_eq!(decision["direction"]["enum"], json!(DIRECTIONS));
    }
}
