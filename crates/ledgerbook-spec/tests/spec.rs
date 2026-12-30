use std::time::Duration;

use ledgerbook::domain::{Direction, Observation, Value as Observed};
use ledgerbook_spec::*;
use ledgerbook_testkit::mutate::each_change;
use serde_json::{json, Value as Json};

const SPEC: &str = r#"
spec = 1
measurement = "cold-load"
command = ["./bench.sh", "--model", "{model}", "--context", "{context}"]
timeout = "10m"
repeat = 5
warmup = 1
conditions = { cache = "cold" }

[grid]
model = ["devstral-q3ks", "qwen-q4"]
context = [4096, 8192]
"#;

#[test]
fn a_spec_reads_its_fields() {
    let spec = Spec::parse(SPEC).expect("a valid spec");
    assert_eq!(spec.measurement, "cold-load");
    assert_eq!(spec.timeout, Duration::from_secs(600));
    assert_eq!((spec.repeat, spec.warmup), (5, 1));
    assert_eq!(
        spec.conditions.get("cache").map(String::as_str),
        Some("cold")
    );
}

#[test]
fn the_grid_is_every_combination_in_grid_order() {
    let cells = Spec::parse(SPEC).unwrap().cells().unwrap();
    let described: Vec<String> = cells
        .iter()
        .map(|cell| {
            cell.params
                .iter()
                .map(|(k, v)| format!("{k}={}", v.render()))
                .collect::<Vec<_>>()
                .join(" ")
        })
        .collect();
    assert_eq!(
        described,
        [
            "context=4096 model=devstral-q3ks",
            "context=4096 model=qwen-q4",
            "context=8192 model=devstral-q3ks",
            "context=8192 model=qwen-q4",
        ]
    );
}

#[test]
fn placeholders_are_filled_per_cell() {
    let spec = Spec::parse(SPEC).unwrap();
    let cell = &spec.cells().unwrap()[2];
    assert_eq!(
        spec.command_for(cell).unwrap().unwrap(),
        [
            "./bench.sh",
            "--model",
            "devstral-q3ks",
            "--context",
            "8192"
        ]
    );
}

#[test]
fn grid_values_become_conditions_next_to_the_spec_conditions() {
    let spec = Spec::parse(SPEC).unwrap();
    let conditions = spec.conditions_for(&spec.cells().unwrap()[0]);
    assert_eq!(conditions.get("cache").map(String::as_str), Some("cold"));
    assert_eq!(
        conditions.get("model").map(String::as_str),
        Some("devstral-q3ks")
    );
    assert_eq!(conditions.get("context").map(String::as_str), Some("4096"));
}

#[test]
fn the_default_group_is_the_grid_values() {
    let spec = Spec::parse(SPEC).unwrap();
    let cell = &spec.cells().unwrap()[0];
    assert_eq!(
        spec.group_for(cell).unwrap().as_deref(),
        Some("4096_devstral-q3ks")
    );
}

#[test]
fn a_group_template_is_filled_and_checked() {
    let text = SPEC.replace("[grid]", "group = \"{model}\"\n[grid]");
    let spec = Spec::parse(&text).unwrap();
    let cell = &spec.cells().unwrap()[0];
    assert_eq!(
        spec.group_for(cell).unwrap().as_deref(),
        Some("devstral-q3ks")
    );
}

#[test]
fn a_gridless_cell_uses_the_measurement_unless_a_group_is_set() {
    let text =
        "spec = 1\nmeasurement = \"m\"\ncommand = [\"bench\"]\ntimeout = \"5s\"\nrepeat = 2\n";
    let spec = Spec::parse(text).unwrap();
    let cells = spec.cells().unwrap();
    assert_eq!(cells.len(), 1);
    assert_eq!(spec.group_for(&cells[0]).unwrap().as_deref(), Some("m"));
    let named = Spec::parse(&format!("{text}group = 'custom'\n")).unwrap();
    let cells = named.cells().unwrap();
    assert_eq!(
        named.group_for(&cells[0]).unwrap().as_deref(),
        Some("custom")
    );
}

#[test]
fn braces_escape_and_unknown_placeholders_are_refused() {
    let text = SPEC.replace("\"--model\", \"{model}\"", "\"{{literal}}\", \"{model}\"");
    let spec = Spec::parse(&text).unwrap();
    assert_eq!(
        spec.command_for(&spec.cells().unwrap()[0])
            .unwrap()
            .unwrap()[1],
        "{literal}"
    );
    let text = SPEC.replace("{context}", "{contxt}");
    assert!(matches!(
        Spec::parse(&text),
        Err(SpecError::Placeholder { name, field, known })
            if name == "contxt"
                && field.as_deref() == Some("command[4]")
                && known == vec!["context".to_string(), "model".to_string()]
    ));
}

#[test]
fn a_stray_brace_is_refused() {
    for bad in ["a}b", "a{b", "{}", "{a b}"] {
        let text = SPEC.replace("\"./bench.sh\"", &format!("\"{bad}\""));
        let refused = Spec::parse(&text);
        assert!(
            matches!(refused, Err(SpecError::Invalid(_))),
            "{bad} should be refused"
        );
        // The words are what a person reads to fix the spec, so they are tested here.
        let message = refused.unwrap_err().to_string();
        assert!(message.contains("{{ or }}"), "{message}");
    }
}

#[test]
fn a_grid_over_the_limit_is_refused_before_it_is_built() {
    let values: Vec<String> = (0..40).map(|i| i.to_string()).collect();
    let text = SPEC.replace(
        "model = [\"devstral-q3ks\", \"qwen-q4\"]\ncontext = [4096, 8192]",
        &format!("a = [{v}]\nb = [{v}]\nc = [{v}]", v = values.join(",")),
    );
    let text = text.replace(
        "command = [\"./bench.sh\", \"--model\", \"{model}\", \"--context\", \"{context}\"]",
        "command = [\"bench\"]",
    );
    let spec = Spec::parse(&text).unwrap();
    assert_eq!(spec.cells(), Err(SpecError::TooLarge(64_000)));
}

#[test]
fn a_name_both_grid_and_condition_is_refused() {
    let text = SPEC.replace(
        "conditions = { cache = \"cold\" }",
        "conditions = { model = \"x\" }",
    );
    assert_eq!(
        Spec::parse(&text),
        Err(SpecError::NameClash("model".into()))
    );
}

#[test]
fn required_fields_and_ranges_are_checked() {
    let base =
        "spec = 1\nmeasurement = \"m\"\ncommand = [\"bench\"]\ntimeout = \"5s\"\nrepeat = 1\n";
    assert!(Spec::parse(base).is_ok());
    assert!(Spec::parse(&base.replace("repeat = 1", "repeat = 0")).is_err());
    assert!(Spec::parse(&base.replace("spec = 1", "spec = 2")).is_err());
    assert!(Spec::parse(&base.replace("timeout = \"5s\"", "timeout = \"0s\"")).is_err());
    assert!(Spec::parse(&base.replace("timeout = \"5s\"", "timeout = \"5\"")).is_err());
    assert!(Spec::parse(&base.replace("command = [\"bench\"]", "command = []")).is_err());
    assert!(Spec::parse(&base.replace("measurement = \"m\"", "measurement = \"a b\"")).is_err());
    assert!(Spec::parse(&format!("{base}colour = \"red\"\n")).is_err());
    assert!(Spec::parse(&format!("{base}\n[grid]\nx = []\n")).is_err());
    assert!(Spec::parse(&format!("{base}\n[grid]\nx = [[1]]\n")).is_err());
}

#[test]
fn timeouts_are_parsed_in_their_units() {
    assert_eq!(parse_timeout("500ms").unwrap(), Duration::from_millis(500));
    assert_eq!(parse_timeout("30s").unwrap(), Duration::from_secs(30));
    assert_eq!(parse_timeout("2h").unwrap(), Duration::from_secs(7200));
    assert!(parse_timeout("1d").is_err());
    assert!(parse_timeout("m").is_err());
    assert!(parse_timeout("99999999999999999999h").is_err());
}

#[test]
fn the_hash_identifies_the_bytes() {
    assert_eq!(
        sha256_hex(b"abc"),
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );
}

const SERVICE: &str = r#"
[service]
command = ["./server", "--model", "{model}"]
ready = "http://127.0.0.1:8080/health"
ready_timeout = "5m"
"#;

fn with_service(extra: &str) -> String {
    // A table must come after the plain fields, so the service goes before the grid.
    SPEC.replace("[grid]", &format!("{}{extra}\n[grid]", SERVICE))
}

#[test]
fn a_service_is_read_with_its_cell_lifetime_by_default() {
    let spec = Spec::parse(&with_service("")).expect("a valid spec");
    let service = spec.service.as_ref().expect("a service");
    assert_eq!(service.ready, "http://127.0.0.1:8080/health");
    assert_eq!(service.ready_timeout, Duration::from_secs(300));
    assert_eq!(service.lifetime, Lifetime::Cell);
}

#[test]
fn the_service_command_is_filled_per_cell() {
    let spec = Spec::parse(&with_service("")).unwrap();
    let cell = &spec.cells().unwrap()[0];
    assert_eq!(
        spec.service_command_for(cell).unwrap().unwrap(),
        ["./server", "--model", "devstral-q3ks"]
    );
    let plain = Spec::parse(SPEC).unwrap();
    assert_eq!(plain.service_command_for(cell).unwrap(), None);
}

#[test]
fn a_run_lifetime_is_read() {
    let text = with_service("").replace(
        "ready_timeout = \"5m\"",
        "ready_timeout = \"5m\"\nlifetime = \"run\"",
    );
    assert_eq!(
        Spec::parse(&text).unwrap().service.unwrap().lifetime,
        Lifetime::Run
    );
}

#[test]
fn a_placeholder_in_the_service_command_must_name_a_grid_parameter() {
    let text = with_service("").replace("{model}\"]\nready", "{modl}\"]\nready");
    assert!(matches!(
        Spec::parse(&text),
        Err(SpecError::Placeholder { name, field, .. })
            if name == "modl" && field.as_deref() == Some("service.command[2]")
    ));
}

#[test]
fn a_service_needs_a_command_a_url_and_a_time_limit() {
    let good = with_service("");
    assert!(Spec::parse(&good).is_ok());
    for (from, to) in [
        (
            "command = [\"./server\", \"--model\", \"{model}\"]",
            "command = []",
        ),
        ("http://127.0.0.1:8080/health", "ftp://127.0.0.1/health"),
        ("http://127.0.0.1:8080/health", "http://"),
        ("ready_timeout = \"5m\"", "ready_timeout = \"0s\""),
        (
            "ready_timeout = \"5m\"",
            "lifetime = \"forever\"\nready_timeout = \"5m\"",
        ),
        (
            "ready_timeout = \"5m\"",
            "ready_timeout = \"5m\"\ncolour = \"red\"",
        ),
    ] {
        assert!(
            Spec::parse(&good.replace(from, to)).is_err(),
            "{to} should be refused"
        );
    }
    let without_timeout = good.replace("ready_timeout = \"5m\"\n", "");
    assert!(
        Spec::parse(&without_timeout).is_err(),
        "a service needs a time limit"
    );
}

/// The schema accepts and refuses the same specs as the parser, for every one-field change of a
/// spec. The base spec uses no placeholders, because a placeholder depends on the grid: that
/// cross-field rule (and name clashes and the cell limit) is not in the schema. The schema says
/// so, and [`Spec::parse`] and [`Spec::cells`] check them; unit tests cover them.
#[test]
fn the_schema_and_the_parser_agree_on_every_one_field_change() {
    let checked = agree_on_every_one_field_change(FULL);
    assert!(checked > 100, "only {checked} changes checked");
}

/// The same, for a spec whose run is its service: no command, and a GET.
#[test]
fn the_schema_and_the_parser_agree_on_a_spec_without_a_command() {
    let checked = agree_on_every_one_field_change(WITHOUT_COMMAND);
    assert!(checked > 50, "only {checked} changes checked");
}

/// The same, for a request whose body is read from a file.
#[test]
fn the_schema_and_the_parser_agree_on_a_body_file() {
    let checked = agree_on_every_one_field_change(WITH_BODY_FILE);
    assert!(checked > 50, "only {checked} changes checked");
    // A body and a body file together: a change no one-field change of these bases makes.
    let both = WITH_BODY_FILE.replace("body_file =", "body = \"x\"\nbody_file =");
    let validator = jsonschema::validator_for(&schema()).expect("a valid schema");
    let value = serde_json::to_value(toml::from_str::<toml::Table>(&both).unwrap()).unwrap();
    assert!(Spec::parse(&both).is_err());
    assert!(!validator.is_valid(&value));
}

const WITH_BODY_FILE: &str = r#"
spec = 1
measurement = "load"
command = ["./bench"]
timeout = "10m"
repeat = 1

[http]
url = "http://example.test/v1/completions"
method = "POST"
body_file = "prompts/fixed.json"
content_type = "application/json"
"#;

const WITHOUT_COMMAND: &str = r#"
spec = 1
measurement = "load"
timeout = "10m"
repeat = 1
http = { url = "http://example.test/ready" }

[service]
command = ["./server"]
ready = "http://example.test/health"
ready_timeout = "5m"
lifetime = "run"
"#;

const FULL: &str = r#"
spec = 1
measurement = "cold-load"
command = ["./bench.sh", "--fixed"]
timeout = "10m"
repeat = 5
warmup = 1
group = "fixed"
conditions = { cache = "cold" }

[http]
url = "http://example.test/v1/completions"
method = "POST"
body = '{{"prompt": "hello"}}'
content_type = "application/json"

[service]
command = ["./server", "--fixed"]
ready = "http://example.test/health"
ready_timeout = "5m"
lifetime = "run"

[[prediction]]
name = "memory_estimate"
of = "service_peak_memory"
command = ["./estimate", "--fixed"]
value = "/memory/total"
unit = "GiB"

[grid]
model = ["devstral-q3ks", "qwen-q4"]
"#;

const WORKFLOW: &str = r#"
spec = 1
measurement = "build"
command = ["make"]
timeout = "10m"
repeat = 3
setup = ["./setup.sh"]
prepare = ["./prepare.sh"]
cleanup = ["./cleanup.sh"]
order = "shuffled"
seed = 7
env = { CARGO_TERM_COLOR = "never" }
conditions_from = { kernel = ["uname", "-r"] }
digests = { runner = "target/release/runner" }

[[cell]]
name = "host"
command = ["./host.sh"]
env = { MODE = "host" }
prepare = ["./fresh.sh"]
conditions = { place = "host" }

[[cell]]
name = "guest"
"#;

/// The same, for the workflow fields of ADR yufv.
#[test]
fn the_schema_and_the_parser_agree_on_the_workflow_fields() {
    let checked = agree_on_every_one_field_change(WORKFLOW);
    assert!(checked > 50, "only {checked} changes checked");
}

fn agree_on_every_one_field_change(base_text: &str) -> usize {
    let validator = jsonschema::validator_for(&schema()).expect("a valid schema");
    let base: Json = toml::from_str::<toml::Table>(base_text)
        .map(|table| serde_json::to_value(table).unwrap())
        .unwrap();
    each_change(&base, |value, path, how| {
        // A change TOML cannot write (null) is not a spec, so there is nothing to compare.
        let text = toml::to_string(value).ok()?;
        let parser = Spec::parse(&text).is_ok();
        let schema = validator.is_valid(value);
        assert_eq!(
            parser, schema,
            "{how} {path:?}: parser accepts {parser}, schema accepts {schema}:\n{text}"
        );
        Some(())
    })
}

// ---- requests, predictions and specs without a command (ADR 23x5) ----

const BASE: &str =
    "spec = 1\nmeasurement = \"m\"\ncommand = [\"bench\"]\ntimeout = \"5s\"\nrepeat = 1\n";

fn first_cell(spec: &Spec) -> Cell {
    spec.cells().unwrap().remove(0)
}

#[test]
fn an_http_table_is_a_get_by_default() {
    let spec = Spec::parse(&format!(
        "{BASE}http = {{ url = \"http://h.test/ready\" }}\n"
    ))
    .expect("a valid spec");
    let request = spec.request_for(&first_cell(&spec)).unwrap().unwrap();
    assert_eq!(
        request,
        CellRequest {
            method: Method::Get,
            url: "http://h.test/ready".into(),
            body: None,
        }
    );
}

#[test]
fn a_post_has_its_body_filled_per_cell_and_json_as_its_default_type() {
    let text = format!(
        "{BASE}[http]\nurl = \"http://h.test/v1\"\nmethod = \"POST\"\nbody = '{{{{\"model\": \"{{model}}\"}}}}'\n[grid]\nmodel = [\"qwen\"]\n"
    );
    let spec = Spec::parse(&text).expect("a valid spec");
    let request = spec.request_for(&first_cell(&spec)).unwrap().unwrap();
    assert_eq!(request.method, Method::Post);
    assert_eq!(
        request.body,
        Some(CellBody {
            content_type: "application/json".into(),
            source: BodySource::Text("{\"model\": \"qwen\"}".into()),
        })
    );
    assert_eq!(request.body_file(), None);
    let typed = text.replace(
        "method = \"POST\"",
        "method = \"POST\"\ncontent_type = \"text/plain\"",
    );
    let spec = Spec::parse(&typed).unwrap();
    let request = spec.request_for(&first_cell(&spec)).unwrap().unwrap();
    assert_eq!(request.body.unwrap().content_type, "text/plain");
}

#[test]
fn the_string_form_of_http_is_refused_and_the_table_form_named() {
    let error = Spec::parse(&format!("{BASE}http = \"http://h.test/ready\"\n")).unwrap_err();
    assert!(
        matches!(&error, SpecError::Invalid(detail) if detail.contains("url = ")),
        "{error}"
    );
}

#[test]
fn a_request_that_is_not_well_formed_is_refused() {
    for bad in [
        "http = { url = \"ftp://h.test\" }",
        "http = { method = \"POST\" }",
        "http = { url = \"http://h.test\", method = \"PUT\" }",
        "http = { url = \"http://h.test\", body = \"x\" }",
        "http = { url = \"http://h.test\", method = \"GET\", body = \"x\" }",
        "http = { url = \"http://h.test\", method = \"POST\", content_type = \"a/b\" }",
        "http = { url = \"http://h.test\", method = \"POST\", body = \"x\", content_type = \" a\" }",
        "http = { url = \"http://h.test\", method = \"POST\", body = \"x\", content_type = \"a\\nb\" }",
        "http = { url = \"http://h.test\", colour = \"red\" }",
        "http = { url = \"http://h.test\", method = \"POST\", body = \"{nope}\" }",
        "http = { url = \"http://h.test\", method = \"POST\", body_file = \"{nope}.json\" }",
        "http = { url = \"http://h.test\", method = \"POST\", body_file = \"\" }",
    ] {
        assert!(
            Spec::parse(&format!("{BASE}{bad}\n")).is_err(),
            "{bad} should be refused"
        );
    }
}

#[test]
fn a_body_file_names_its_path_with_the_cell_filled_in_and_json_as_its_default_type() {
    let text = format!(
        "{BASE}[http]\nurl = \"http://h.test/v1\"\nmethod = \"POST\"\nbody_file = \"prompts/{{context}}.json\"\n[grid]\ncontext = [4096]\n"
    );
    let spec = Spec::parse(&text).expect("a valid spec");
    let request = spec.request_for(&first_cell(&spec)).unwrap().unwrap();
    assert_eq!(
        request.body,
        Some(CellBody {
            content_type: "application/json".into(),
            source: BodySource::File("prompts/4096.json".into()),
        })
    );
    assert_eq!(request.body_file(), Some("prompts/4096.json"));
    let typed = text.replace(
        "method = \"POST\"",
        "method = \"POST\"\ncontent_type = \"text/plain\"",
    );
    let spec = Spec::parse(&typed).unwrap();
    let request = spec.request_for(&first_cell(&spec)).unwrap().unwrap();
    assert_eq!(request.body.unwrap().content_type, "text/plain");
    let unknown = text.replace("{context}", "{size}");
    assert_eq!(
        Spec::parse(&unknown).unwrap_err(),
        SpecError::Placeholder {
            name: "size".into(),
            field: Some("http.body_file".into()),
            known: vec!["context".into()],
        }
    );
}

#[test]
fn a_body_file_with_a_body_or_without_post_is_refused() {
    for (bad, says) in [
        (
            "http = { url = \"http://h.test\", method = \"POST\", body = \"x\", body_file = \"b.json\" }",
            "set one",
        ),
        (
            "http = { url = \"http://h.test\", body_file = \"b.json\" }",
            "POST",
        ),
        (
            "http = { url = \"http://h.test\", method = \"GET\", body_file = \"b.json\" }",
            "POST",
        ),
    ] {
        let error = Spec::parse(&format!("{BASE}{bad}\n")).unwrap_err();
        assert!(
            matches!(&error, SpecError::Invalid(detail) if detail.contains(says)),
            "{bad}: {error}"
        );
    }
}

const PREDICTION: &str = "[[prediction]]\nname = \"estimate\"\nof = \"service_peak_memory\"\ncommand = [\"./estimate\", \"{model}\"]\nvalue = \"/memory/total\"\nunit = \"GiB\"\n";

fn with_prediction(extra: &str) -> String {
    format!("{BASE}{PREDICTION}{extra}\n[grid]\nmodel = [\"qwen\"]\n")
}

#[test]
fn a_prediction_reads_its_fields_and_fills_its_command_per_cell() {
    let spec = Spec::parse(&with_prediction("")).expect("a valid spec");
    let prediction = &spec.predictions[0];
    assert_eq!(
        (
            prediction.name.as_str(),
            prediction.of.as_str(),
            prediction.value.as_str(),
            prediction.unit.as_str()
        ),
        ("estimate", "service_peak_memory", "/memory/total", "GiB")
    );
    assert_eq!(
        prediction.command_for(&first_cell(&spec)).unwrap(),
        ["./estimate", "qwen"]
    );
    assert_eq!(prediction.condition(), "prediction.estimate");
}

#[test]
fn a_prediction_that_is_not_well_formed_is_refused() {
    let good = with_prediction("");
    for (from, to) in [
        ("name = \"estimate\"", "name = \"an estimate\""),
        (
            "name = \"estimate\"",
            &format!("name = \"{}\"", "e".repeat(118)),
        ),
        ("of = \"service_peak_memory\"", "of = \"peak memory\""),
        ("of = \"service_peak_memory\"", "of = \"estimate\""),
        ("[\"./estimate\", \"{model}\"]", "[]"),
        ("{model}", "{modl}"),
        ("\"/memory/total\"", "\"memory\""),
        ("\"/memory/total\"", "\"/a~2\""),
        ("unit = \"GiB\"", "unit = \" \""),
        ("unit = \"GiB\"", "unit = \"GiB\"\ncolour = \"red\""),
    ] {
        let text = good.replace(from, to);
        assert_ne!(text, good, "{from} is in the spec");
        assert!(Spec::parse(&text).is_err(), "{to} should be refused");
    }
    let pointer = good.replace("\"/memory/total\"", "\"\"");
    assert!(
        Spec::parse(&pointer).is_ok(),
        "the empty pointer is the whole output"
    );
    let escaped = good.replace("\"/memory/total\"", "\"/a~0b/c~1d\"");
    assert!(Spec::parse(&escaped).is_ok());
}

#[test]
fn prediction_names_are_unique_and_none_is_measured_by_another() {
    let twice = with_prediction(PREDICTION);
    assert!(matches!(Spec::parse(&twice), Err(SpecError::Invalid(_))));
    let other = PREDICTION
        .replace("name = \"estimate\"", "name = \"second\"")
        .replace("of = \"service_peak_memory\"", "of = \"estimate\"");
    assert!(matches!(
        Spec::parse(&with_prediction(&other)),
        Err(SpecError::Invalid(_))
    ));
    let pair = PREDICTION.replace("name = \"estimate\"", "name = \"second\"");
    assert_eq!(
        Spec::parse(&with_prediction(&pair))
            .unwrap()
            .predictions
            .len(),
        2
    );
}

#[test]
fn a_spec_with_a_service_may_leave_out_its_command() {
    let text = with_service("").replace(
        "command = [\"./bench.sh\", \"--model\", \"{model}\", \"--context\", \"{context}\"]\n",
        "",
    );
    let spec = Spec::parse(&text).expect("a spec whose run is its service");
    let cell = first_cell(&spec);
    assert_eq!(spec.command_for(&cell).unwrap(), None);
    assert_eq!(spec.describe(&cell).unwrap()["command"], Json::Null);
}

#[test]
fn a_spec_without_a_service_still_needs_a_command() {
    let text = BASE.replace("command = [\"bench\"]\n", "");
    let error = Spec::parse(&text).unwrap_err();
    assert!(
        matches!(&error, SpecError::Invalid(detail) if detail.contains("command")),
        "{error}"
    );
    let validator = jsonschema::validator_for(&schema()).unwrap();
    let value: Json = serde_json::to_value(toml::from_str::<toml::Table>(&text).unwrap()).unwrap();
    assert!(!validator.is_valid(&value), "the schema refuses it too");
}

// ---- concurrent copies (ADR dz8c) ----

#[test]
fn copies_are_read_and_recorded_as_a_condition_of_every_cell() {
    let spec = Spec::parse(&format!("{BASE}copies = 4\n")).expect("a valid spec");
    let cell = first_cell(&spec);
    assert!(spec.has_copies());
    assert_eq!(spec.copies_for(&cell).unwrap(), Some(4));
    assert_eq!(
        spec.conditions_for(&cell).get("copies").map(String::as_str),
        Some("4")
    );
    assert_eq!(spec.describe(&cell).unwrap()["copies"], json!(4));
    let plain = Spec::parse(BASE).unwrap();
    assert!(!plain.has_copies());
    assert_eq!(plain.copies_for(&first_cell(&plain)).unwrap(), None);
    assert!(!plain
        .conditions_for(&first_cell(&plain))
        .contains_key("copies"));
    assert_eq!(
        plain.describe(&first_cell(&plain)).unwrap()["copies"],
        Json::Null
    );
}

#[test]
fn a_grid_parameter_named_copies_sets_the_copies_of_each_cell() {
    let spec = Spec::parse(&format!(
        "{BASE}group = \"n{{copies}}\"\n[grid]\ncopies = [1, 4]\n"
    ))
    .expect("a valid spec");
    assert!(spec.has_copies());
    let cells = spec.cells().unwrap();
    let copies: Vec<Option<u32>> = cells.iter().map(|c| spec.copies_for(c).unwrap()).collect();
    assert_eq!(copies, [Some(1), Some(4)]);
    assert_eq!(
        spec.conditions_for(&cells[1])
            .get("copies")
            .map(String::as_str),
        Some("4")
    );
    assert_eq!(spec.group_for(&cells[1]).unwrap().as_deref(), Some("n4"));
}

#[test]
fn copies_outside_1_to_64_or_not_whole_are_refused() {
    for bad in ["0", "65", "-1", "1.5", "\"4\"", "true"] {
        let error = Spec::parse(&format!("{BASE}copies = {bad}\n")).unwrap_err();
        assert!(matches!(error, SpecError::Invalid(_)), "{bad}: {error}");
        let error = Spec::parse(&format!("{BASE}[grid]\ncopies = [2, {bad}]\n")).unwrap_err();
        assert!(
            matches!(error, SpecError::Invalid(_)),
            "grid {bad}: {error}"
        );
    }
    for good in ["1", "64"] {
        assert!(Spec::parse(&format!("{BASE}copies = {good}\n")).is_ok());
        assert!(Spec::parse(&format!("{BASE}[grid]\ncopies = [{good}]\n")).is_ok());
    }
}

#[test]
fn copies_as_a_number_and_a_grid_parameter_at_once_are_refused() {
    let error = Spec::parse(&format!("{BASE}copies = 2\n[grid]\ncopies = [1, 4]\n")).unwrap_err();
    assert!(
        matches!(&error, SpecError::Invalid(detail) if detail.contains("set one")),
        "{error}"
    );
}

#[test]
fn copies_refuse_a_service_a_request_and_a_prediction() {
    let others = [
        "http = { url = \"http://h.test/ready\" }\n".to_string(),
        "[service]\ncommand = [\"srv\"]\nready = \"http://h.test/health\"\nready_timeout = \"1m\"\n".to_string(),
        PREDICTION.replace("{model}", "x"),
    ];
    for other in &others {
        assert!(Spec::parse(&format!("{BASE}{other}")).is_ok(), "{other}");
        for copies in ["copies = 2\n", ""] {
            let grid = if copies.is_empty() {
                "[grid]\ncopies = [2]\n"
            } else {
                ""
            };
            let text = format!("{BASE}{copies}{other}{grid}");
            let error = Spec::parse(&text).unwrap_err();
            assert!(
                matches!(&error, SpecError::Invalid(detail) if detail.contains("copies")),
                "{text}: {error}"
            );
        }
    }
}

#[test]
fn copies_is_not_also_a_condition() {
    let fixed = format!("{BASE}copies = 2\nconditions = {{ copies = \"8\" }}\n");
    assert!(matches!(Spec::parse(&fixed), Err(SpecError::Invalid(_))));
    let grid = format!("{BASE}conditions = {{ copies = \"8\" }}\n[grid]\ncopies = [2]\n");
    assert_eq!(
        Spec::parse(&grid),
        Err(SpecError::NameClash("copies".into()))
    );
    let without = format!("{BASE}conditions = {{ copies = \"8\" }}\n");
    assert!(Spec::parse(&without).is_ok(), "only a fact without copies");
}

// ---- observations read from a command's JSON (ADR dz8c) ----

const OBSERVE: &str = "[[observe]]\nname = \"peak\"\npointer = \"/memory/peak\"\nunit = \"MiB\"\nbetter = \"lower\"\n\n[[observe]]\nname = \"rate\"\npointer = \"/rate\"\nunit = \"tok/s\"\nbetter = \"higher\"\n\n[[observe]]\nname = \"size\"\npointer = \"/size\"\nunit = \"bytes\"\n\n[[observe]]\nname = \"ok\"\npointer = \"/ok\"\nkind = \"flag\"\n\n[[observe]]\nname = \"engine\"\npointer = \"/engine/name\"\nkind = \"text\"\n";

fn observed(extra: &str) -> Result<Spec, SpecError> {
    Spec::parse(&format!("{BASE}{extra}"))
}

#[test]
fn observe_entries_read_their_kinds_units_and_directions() {
    let spec = observed(OBSERVE).expect("a valid spec");
    let kinds: Vec<(&str, &str, ObserveKind)> = spec
        .observe
        .iter()
        .map(|o| (o.name.as_str(), o.pointer.as_str(), o.kind.clone()))
        .collect();
    let number = |unit: &str, better| ObserveKind::Number {
        unit: unit.into(),
        better,
    };
    assert_eq!(
        kinds,
        [
            (
                "peak",
                "/memory/peak",
                number("MiB", Direction::LowerIsBetter)
            ),
            ("rate", "/rate", number("tok/s", Direction::HigherIsBetter)),
            ("size", "/size", number("bytes", Direction::NoPreference)),
            ("ok", "/ok", ObserveKind::Flag),
            ("engine", "/engine/name", ObserveKind::Text),
        ]
    );
}

#[test]
fn an_observe_entry_that_is_not_well_formed_is_refused() {
    let entry = "[[observe]]\nname = \"peak\"\npointer = \"/memory/peak\"\nunit = \"MiB\"\n";
    assert!(observed(entry).is_ok());
    for (from, to, says) in [
        ("name = \"peak\"", "name = \"a peak\"", "observe[0].name"),
        ("\"/memory/peak\"", "\"memory/peak\"", "JSON Pointer"),
        ("\"/memory/peak\"", "\"/a~2\"", "JSON Pointer"),
        ("unit = \"MiB\"\n", "", "needs a unit"),
        ("unit = \"MiB\"", "unit = \" \"", "blank"),
        (
            "unit = \"MiB\"",
            "unit = \"MiB\"\nkind = \"flag\"",
            "flag or text",
        ),
        (
            "unit = \"MiB\"",
            "kind = \"text\"\nbetter = \"lower\"",
            "flag or text",
        ),
        (
            "unit = \"MiB\"",
            "kind = \"flag\"\nunit = \"x\"",
            "flag or text",
        ),
        (
            "unit = \"MiB\"",
            "unit = \"MiB\"\nbetter = \"up\"",
            "better",
        ),
        (
            "unit = \"MiB\"",
            "unit = \"MiB\"\nkind = \"predicted\"",
            "kind",
        ),
        (
            "unit = \"MiB\"",
            "unit = \"MiB\"\ncolour = \"red\"",
            "colour",
        ),
    ] {
        let text = entry.replace(from, to);
        assert_ne!(text, entry, "{from} is in the entry");
        let error = observed(&text).unwrap_err();
        assert!(
            matches!(&error, SpecError::Invalid(detail) if detail.contains(says)),
            "{to}: {error}"
        );
    }
    assert!(observed(&entry.replace("\"/memory/peak\"", "\"\"")).is_ok());
    assert!(observed(&entry.replace("\"/memory/peak\"", "\"/a~0b/c~1d\"")).is_ok());
    assert!(
        observed(&entry.replace("\"/memory/peak\"", "\"/{model}\"")).is_ok(),
        "a pointer is literal: a brace is a character of a key, not a placeholder"
    );
}

#[test]
fn observe_names_are_unique_and_not_a_predictions_name() {
    let entry = "[[observe]]\nname = \"peak\"\npointer = \"/p\"\nunit = \"MiB\"\n";
    let twice = observed(&format!("{entry}{entry}")).unwrap_err();
    assert!(
        matches!(&twice, SpecError::Invalid(detail) if detail.contains("twice")),
        "{twice}"
    );
    let clash = format!(
        "{}{entry}",
        PREDICTION
            .replace("{model}", "x")
            .replace("estimate", "peak")
    );
    let error = observed(&clash).unwrap_err();
    assert!(
        matches!(&error, SpecError::Invalid(detail) if detail.contains("prediction")),
        "{error}"
    );
}

#[test]
fn observe_needs_a_command() {
    let text = format!(
        "spec = 1\nmeasurement = \"m\"\ntimeout = \"5s\"\nrepeat = 1\n[[observe]]\nname = \"x\"\npointer = \"/x\"\nunit = \"ms\"\n{SERVICE}"
    );
    let error = Spec::parse(&text).unwrap_err();
    assert!(
        matches!(&error, SpecError::Invalid(detail) if detail.contains("no command")),
        "{error}"
    );
}

#[test]
fn observations_are_read_from_any_json_by_their_pointers() {
    let spec = observed(OBSERVE).unwrap();
    let output =
        br#"{"memory": {"peak": 812.5}, "rate": 31, "size": 7, "ok": true, "engine": {"name": "llama"}, "other": [1]}"#;
    let observations = spec
        .read_observations(output)
        .expect("every pointer finds its value");
    let number = |name: &str, value, unit: &str, better| Observation {
        name: name.into(),
        value: Observed::Number {
            value,
            unit: unit.into(),
            better,
        },
    };
    assert_eq!(
        observations,
        [
            number("peak", 812.5, "MiB", Direction::LowerIsBetter),
            number("rate", 31.0, "tok/s", Direction::HigherIsBetter),
            number("size", 7.0, "bytes", Direction::NoPreference),
            Observation {
                name: "ok".into(),
                value: Observed::Flag(true)
            },
            Observation {
                name: "engine".into(),
                value: Observed::Text("llama".into())
            },
        ]
    );
}

#[test]
fn an_equals_value_must_be_of_the_entrys_kind_and_is_checked_against_the_output() {
    let entry = |extra: &str| {
        observed(&format!(
            "[[observe]]\nname = \"status\"\npointer = \"/status\"\n{extra}\n"
        ))
    };
    let status = entry("unit = \"code\"\nequals = 0").expect("a number equals");
    assert_eq!(status.observe[0].equals, Some(json!(0)));
    assert!(entry("kind = \"flag\"\nequals = true").is_ok());
    assert!(entry("kind = \"text\"\nequals = \"ok\"").is_ok());
    for extra in [
        "unit = \"code\"\nequals = \"0\"",
        "unit = \"code\"\nequals = true",
        "kind = \"flag\"\nequals = 1",
        "kind = \"text\"\nequals = 1",
    ] {
        let error = entry(extra).unwrap_err();
        assert!(error.to_string().contains("equals must be"), "{error}");
    }

    // A run passes when the pointer finds the value its entry names, 0 and 0.0 alike.
    assert!(status.read_observations(br#"{"status": 0.0}"#).is_ok());
    let error = status.read_observations(br#"{"status": 1}"#).unwrap_err();
    assert_eq!(
        error,
        ObserveError::Mismatch(vec![Mismatch {
            name: "status".into(),
            pointer: "/status".into(),
            expected: json!(0),
            found: json!(1),
        }])
    );
    assert!(error
        .to_string()
        .contains("'/status' is 1 where observe 'status' must be 0"));

    // A value of another kind is still a pointer that found the wrong kind, not a mismatch.
    let error = status.read_observations(br#"{"status": "0"}"#).unwrap_err();
    assert!(matches!(error, ObserveError::Unread(_)), "{error:?}");
}

#[test]
fn a_pointer_that_finds_nothing_or_another_kind_is_named_in_the_error() {
    let spec = observed(OBSERVE).unwrap();
    let output = br#"{"memory": {"peak": "812"}, "rate": 31, "size": null, "ok": 1, "engine": {"name": "llama"}}"#;
    let error = spec.read_observations(output).unwrap_err();
    let ObserveError::Unread(unread) = &error else {
        panic!("{error:?}")
    };
    let found: Vec<(&str, Option<JsonKind>)> = unread
        .iter()
        .map(|u| (u.pointer.as_str(), u.found))
        .collect();
    assert_eq!(
        found,
        [
            ("/memory/peak", Some(JsonKind::Text)),
            ("/size", Some(JsonKind::Null)),
            ("/ok", Some(JsonKind::Number)),
        ]
    );
    let renamed = br#"{"memory": {"peak_mib": 812}, "rate": 31, "size": 7, "ok": true, "engine": {"name": "x"}}"#;
    let error = spec.read_observations(renamed).unwrap_err();
    assert_eq!(
        error,
        ObserveError::Unread(vec![Unread {
            name: "peak".into(),
            pointer: "/memory/peak".into(),
            wanted: "number",
            found: None,
        }]),
        "a renamed field is a failure, never a gap"
    );
    assert!(
        error.to_string().contains("'/memory/peak' found nothing"),
        "{error}"
    );
    for not_json in [
        &b"took 8 ms"[..],
        b"",
        b"{\"a\": 1} trailing",
        &[0xff, 0xfe],
    ] {
        assert!(
            matches!(
                spec.read_observations(not_json),
                Err(ObserveError::NotJson(_))
            ),
            "{not_json:?}"
        );
    }
}

#[test]
fn an_escaped_pointer_and_the_empty_pointer_read_what_they_name() {
    let spec = observed(
        "[[observe]]\nname = \"a\"\npointer = \"/a~1b/c~0d/1\"\nunit = \"ms\"\n[[observe]]\nname = \"all\"\npointer = \"\"\nkind = \"text\"\n",
    )
    .unwrap();
    let error = spec
        .read_observations(br#"{"a/b": {"c~d": [0, 5]}}"#)
        .unwrap_err();
    assert!(
        matches!(&error, ObserveError::Unread(u) if u.len() == 1 && u[0].name == "all"),
        "{error:?}"
    );
    let whole = Spec::parse(&format!(
        "{BASE}[[observe]]\nname = \"all\"\npointer = \"\"\nunit = \"ms\"\n"
    ))
    .unwrap();
    assert_eq!(
        whole.read_observations(b"42").unwrap()[0].value,
        Observed::Number {
            value: 42.0,
            unit: "ms".into(),
            better: Direction::NoPreference
        }
    );
    let nested =
        observed("[[observe]]\nname = \"a\"\npointer = \"/a~1b/c~0d/1\"\nunit = \"ms\"\n").unwrap();
    assert_eq!(
        nested
            .read_observations(br#"{"a/b": {"c~d": [0, 5]}}"#)
            .unwrap()[0]
            .value,
        Observed::Number {
            value: 5.0,
            unit: "ms".into(),
            better: Direction::NoPreference
        }
    );
}

const WITH_COPIES_AND_OBSERVE: &str = r#"
spec = 1
measurement = "sandboxes"
command = ["./run-once", "--fixed"]
timeout = "10m"
repeat = 3
copies = 4
conditions = { image = "small" }

[[observe]]
name = "peak"
pointer = "/memory/peak"
unit = "MiB"
better = "lower"

[[observe]]
name = "ok"
pointer = "/ok"
kind = "flag"

[[observe]]
name = "engine"
pointer = "/engine"
kind = "text"
"#;

const WITH_GRID_COPIES: &str = r#"
spec = 1
measurement = "sandboxes"
command = ["./run-once"]
timeout = "10m"
repeat = 3

[grid]
copies = [1, 4]
image = ["small"]
"#;

/// The same agreement of schema and parser, for copies and observe entries.
#[test]
fn the_schema_and_the_parser_agree_on_copies_and_observe() {
    let checked = agree_on_every_one_field_change(WITH_COPIES_AND_OBSERVE);
    assert!(checked > 100, "only {checked} changes checked");
    let checked = agree_on_every_one_field_change(WITH_GRID_COPIES);
    assert!(checked > 50, "only {checked} changes checked");
    // Changes no one-field change of these bases makes: two fields at once.
    let validator = jsonschema::validator_for(&schema()).expect("a valid schema");
    for text in [
        format!("{BASE}copies = 2\n[grid]\ncopies = [1]\n"),
        format!("{BASE}copies = 2\nhttp = {{ url = \"http://h.test\" }}\n"),
        format!("{BASE}http = {{ url = \"http://h.test\" }}\n[grid]\ncopies = [1]\n"),
        format!("{BASE}copies = 2\nconditions = {{ copies = \"1\" }}\n"),
        format!("{BASE}copies = 2\n{}", PREDICTION.replace("{model}", "x")),
        format!(
            "spec = 1\nmeasurement = \"m\"\ntimeout = \"5s\"\nrepeat = 1\n[[observe]]\nname = \"x\"\npointer = \"/x\"\nunit = \"ms\"\n{SERVICE}"
        ),
    ] {
        let value = serde_json::to_value(toml::from_str::<toml::Table>(&text).unwrap()).unwrap();
        assert!(Spec::parse(&text).is_err(), "{text}");
        assert!(!validator.is_valid(&value), "the schema accepts {text}");
    }
}

// ---- a command whose output is not read (ADR dz8c) ----

#[test]
fn output_none_is_read_and_reads_no_output() {
    let spec = Spec::parse(&format!("{BASE}output = \"none\"\n")).expect("a valid spec");
    assert_eq!(spec.output, Output::None);
    assert!(!spec.reads_output());
    assert!(!spec.has_lines());
    assert_eq!(Output::None.name(), "none");
    assert!(Spec::parse(BASE).unwrap().reads_output());
}

#[test]
fn output_none_is_refused_with_observe_by_the_parser_and_the_schema() {
    let validator = jsonschema::validator_for(&schema()).expect("a valid schema");
    let text = format!(
        "{BASE}output = \"none\"\n[[observe]]\nname = \"x\"\npointer = \"/x\"\nunit = \"ms\"\n"
    );
    assert!(
        matches!(Spec::parse(&text), Err(SpecError::Invalid(_))),
        "{text}"
    );
    let value = serde_json::to_value(toml::from_str::<toml::Table>(&text).unwrap()).unwrap();
    assert!(!validator.is_valid(&value), "the schema accepts {text}");
    let alone = format!("{BASE}output = \"none\"\n");
    let value = serde_json::to_value(toml::from_str::<toml::Table>(&alone).unwrap()).unwrap();
    assert!(validator.is_valid(&value), "the schema refuses {alone}");
}

// ---- many runs from one command (ADR dz8c) ----

#[test]
fn output_is_one_by_default_and_lines_when_the_spec_says_so() {
    let one = Spec::parse(BASE).expect("a valid spec");
    assert_eq!(one.output, Output::One);
    assert!(!one.has_lines());
    let lines = Spec::parse(&format!("{BASE}output = \"lines\"\n")).expect("a valid spec");
    assert_eq!(lines.output, Output::Lines);
    assert!(lines.has_lines());
    assert_eq!(Output::Lines.name(), "lines");
    assert_eq!(Output::One.name(), "one");
    let bad = Spec::parse(&format!("{BASE}output = \"many\"\n")).unwrap_err();
    assert!(matches!(bad, SpecError::Invalid(_)), "{bad}");
}

#[test]
fn lines_are_refused_with_copies_a_run_service_http_or_a_prediction_naming_both() {
    for (other, named) in [
        ("copies = 2\n".to_string(), "copies"),
        ("[grid]\ncopies = [1, 2]\n".to_string(), "copies"),
        (
            format!("{}lifetime = \"run\"\n", SERVICE.replace("{model}", "x")),
            "[service]",
        ),
        ("http = { url = \"http://h.test\" }\n".to_string(), "http"),
        (PREDICTION.replace("{model}", "x"), "[[prediction]]"),
    ] {
        let text = format!("{BASE}output = \"lines\"\n{other}");
        let error = Spec::parse(&text).unwrap_err();
        assert!(
            matches!(&error, SpecError::Invalid(detail) if detail.contains("output = \"lines\"") && detail.contains(named)),
            "{text}: {error}"
        );
        let one = format!("{BASE}output = \"one\"\n{other}");
        assert!(Spec::parse(&one).is_ok(), "{one}");
    }
}

#[test]
fn lines_are_read_with_a_service_of_lifetime_cell_and_refused_with_run() {
    // One cell's service serves all of its lines, so the lines are the cell's runs.
    let cell = format!(
        "{BASE}output = \"lines\"\n{}",
        SERVICE.replace("{model}", "x")
    );
    let parsed = Spec::parse(&cell).unwrap_or_else(|e| panic!("{cell}: {e}"));
    assert!(parsed.has_lines());
    assert!(parsed.service.is_some());
    let run = format!("{cell}lifetime = \"run\"\n");
    let error = Spec::parse(&run).unwrap_err();
    assert!(
        matches!(&error, SpecError::Invalid(detail) if detail.contains("lifetime run")),
        "{run}: {error}"
    );
}

const WITH_LINES: &str = r#"
spec = 1
measurement = "cases"
command = ["./run-cases"]
timeout = "1h"
repeat = 3
warmup = 1
output = "lines"

[[observe]]
name = "ok"
pointer = "/ok"
kind = "flag"

[grid]
model = ["small", "large"]
"#;

/// The schema and the parser agree on `output`, alone and with what it may not go with.
#[test]
fn the_schema_and_the_parser_agree_on_output() {
    let checked = agree_on_every_one_field_change(WITH_LINES);
    assert!(checked > 50, "only {checked} changes checked");
    let validator = jsonschema::validator_for(&schema()).expect("a valid schema");
    for text in [
        format!("{BASE}output = \"lines\"\ncopies = 2\n"),
        format!("{BASE}output = \"lines\"\n[grid]\ncopies = [1]\n"),
        format!("{BASE}output = \"lines\"\nhttp = {{ url = \"http://h.test\" }}\n"),
        format!(
            "{BASE}output = \"lines\"\n{}lifetime = \"run\"\n",
            SERVICE.replace("{model}", "x")
        ),
        format!(
            "{BASE}output = \"lines\"\n{}",
            PREDICTION.replace("{model}", "x")
        ),
    ] {
        let value = serde_json::to_value(toml::from_str::<toml::Table>(&text).unwrap()).unwrap();
        assert!(Spec::parse(&text).is_err(), "{text}");
        assert!(!validator.is_valid(&value), "the schema accepts {text}");
    }
    // A service of lifetime cell serves the cell's lines, so the schema and the parser take it.
    let text = format!(
        "{BASE}output = \"lines\"\n{}lifetime = \"cell\"\n",
        SERVICE.replace("{model}", "x")
    );
    let value = serde_json::to_value(toml::from_str::<toml::Table>(&text).unwrap()).unwrap();
    assert!(Spec::parse(&text).is_ok(), "{text}");
    assert!(validator.is_valid(&value), "the schema refuses {text}");
}

// ---- the workflow of ADR yufv ----

#[test]
fn cells_are_a_parameter_with_their_own_command_env_prepare_and_conditions() {
    let spec = Spec::parse(WORKFLOW).expect("a valid spec");
    let cells = spec.cells().unwrap();
    assert_eq!(cells.len(), 2);
    let host = &cells[0];
    assert_eq!(spec.group_for(host).unwrap().as_deref(), Some("host"));
    assert_eq!(spec.command_for(host).unwrap().unwrap(), ["./host.sh"]);
    assert_eq!(spec.prepare_for(host).unwrap().unwrap(), ["./fresh.sh"]);
    assert_eq!(
        spec.env_for(host).unwrap(),
        [
            ("CARGO_TERM_COLOR".to_string(), "never".to_string()),
            ("MODE".to_string(), "host".to_string())
        ]
    );
    assert_eq!(
        spec.conditions_for(host).get("place").map(String::as_str),
        Some("host")
    );
    assert_eq!(
        spec.conditions_for(host).get("cell").map(String::as_str),
        Some("host")
    );
    let guest = &cells[1];
    assert_eq!(
        spec.command_for(guest).unwrap().unwrap(),
        ["make"],
        "the spec's command"
    );
    assert_eq!(spec.prepare_for(guest).unwrap().unwrap(), ["./prepare.sh"]);
    assert_eq!(spec.cleanup_for(guest).unwrap().unwrap(), ["./cleanup.sh"]);
    assert_eq!(spec.setup().unwrap(), ["./setup.sh"]);
    assert_eq!(spec.order, SpecOrder::Shuffled { seed: Some(7) });
    assert_eq!(
        spec.conditions_from,
        [(
            "kernel".to_string(),
            vec!["uname".to_string(), "-r".to_string()]
        )]
    );
    assert_eq!(
        spec.digests,
        [("runner".to_string(), "target/release/runner".to_string())]
    );
}

#[test]
fn cells_cross_a_grid_and_fill_placeholders_in_env_and_steps() {
    let text = format!(
        "{BASE}prepare = [\"cp\", \"{{cell}}\", \"{{size}}\"]\nenv = {{ SIZE = \"{{size}}\" }}\n[[cell]]\nname = \"a\"\n[[cell]]\nname = \"b\"\n[grid]\nsize = [1, 2]\n"
    );
    let spec = Spec::parse(&text).expect("a valid spec");
    let cells = spec.cells().unwrap();
    assert_eq!(cells.len(), 4);
    assert_eq!(
        spec.prepare_for(&cells[3]).unwrap().unwrap(),
        ["cp", "b", "2"]
    );
    assert_eq!(
        spec.env_for(&cells[3]).unwrap(),
        [("SIZE".to_string(), "2".to_string())]
    );
}

#[test]
fn a_spec_without_a_command_needs_one_in_every_cell() {
    let without = "spec = 1\nmeasurement = \"m\"\ntimeout = \"5s\"\nrepeat = 1\n";
    let all = format!(
        "{without}[[cell]]\nname = \"a\"\ncommand = [\"x\"]\n[[cell]]\nname = \"b\"\ncommand = [\"y\"]\n"
    );
    assert!(Spec::parse(&all).expect("valid").has_command());
    let one =
        format!("{without}[[cell]]\nname = \"a\"\ncommand = [\"x\"]\n[[cell]]\nname = \"b\"\n");
    assert!(Spec::parse(&one).is_err());
}

#[test]
fn the_runners_conditions_and_clashes_are_refused() {
    for bad in [
        "conditions = { batch = \"x\" }\n",
        "conditions = { order = \"x\" }\n",
        "[grid]\norder_seed = [1]\n",
        "conditions_from = { batch = [\"x\"] }\n",
    ] {
        assert!(Spec::parse(&format!("{BASE}{bad}")).is_err(), "{bad}");
    }
    let two = format!("{BASE}[[cell]]\nname = \"a\"\n[[cell]]\nname = \"a\"\n");
    assert!(Spec::parse(&two).is_err(), "two cells of one name");
    let grid_cell = format!("{BASE}[[cell]]\nname = \"a\"\n[grid]\ncell = [\"b\"]\n");
    assert!(Spec::parse(&grid_cell).is_err());
    let clash =
        format!("{BASE}digests = {{ runner = \"f\" }}\nconditions = {{ runner_sha256 = \"x\" }}\n");
    assert_eq!(
        Spec::parse(&clash),
        Err(SpecError::NameClash("runner_sha256".into()))
    );
}

#[test]
fn setup_and_conditions_from_have_no_placeholders_and_seed_needs_shuffled() {
    assert!(Spec::parse(&format!(
        "{BASE}setup = [\"x\", \"{{m}}\"]\n[grid]\nm = [1]\n"
    ))
    .is_err());
    assert!(Spec::parse(&format!(
        "{BASE}conditions_from = {{ k = [\"{{m}}\"] }}\n[grid]\nm = [1]\n"
    ))
    .is_err());
    assert!(Spec::parse(&format!("{BASE}seed = 3\n")).is_err());
    assert!(Spec::parse(&format!("{BASE}order = \"interleaved\"\nseed = 3\n")).is_err());
    let shuffled = Spec::parse(&format!("{BASE}order = \"shuffled\"\n")).unwrap();
    assert_eq!(shuffled.order, SpecOrder::Shuffled { seed: None });
    assert_eq!(Spec::parse(BASE).unwrap().order, SpecOrder::Cells);
}

#[test]
fn a_cell_service_needs_the_cells_order() {
    let service =
        "[service]\ncommand = [\"./s\"]\nready = \"http://h.test/\"\nready_timeout = \"5s\"\n";
    assert!(Spec::parse(&format!("{BASE}order = \"interleaved\"\n{service}")).is_err());
    assert!(Spec::parse(&format!(
        "{BASE}order = \"interleaved\"\n{service}lifetime = \"run\"\n"
    ))
    .is_ok());
}

const TWO_CELLS: &str = r#"
spec = 1
measurement = "build"
command = ["make"]
timeout = "10m"
repeat = 1
warmup = 0

[[cell]]
name = "host"
command = ["./host.sh"]

[[cell]]
name = "guest"
command = ["./guest.sh"]
"#;

fn positions(cells: &[(usize, Cell)]) -> Vec<usize> {
    cells.iter().map(|(position, _)| *position).collect()
}

#[test]
fn one_named_cell_is_chosen_and_keeps_its_grid_position() {
    let spec = Spec::parse(TWO_CELLS).unwrap();
    let chosen = spec.cells_named(&["guest".to_string()]).unwrap();
    assert_eq!(positions(&chosen), [2]);
    assert_eq!(
        spec.command_for(&chosen[0].1).unwrap().unwrap(),
        ["./guest.sh"]
    );
}

#[test]
fn two_named_cells_are_chosen_in_grid_order() {
    let spec = Spec::parse(TWO_CELLS).unwrap();
    let both = ["guest".to_string(), "host".to_string()];
    assert_eq!(positions(&spec.cells_named(&both).unwrap()), [1, 2]);
}

#[test]
fn a_grid_cell_is_named_by_its_group_and_keeps_its_position() {
    let spec = Spec::parse(SPEC).unwrap();
    let cells = spec.cells().unwrap();
    let group = spec.group_for(&cells[2]).unwrap().unwrap();
    let chosen = spec.cells_named(std::slice::from_ref(&group)).unwrap();
    assert_eq!(positions(&chosen), [3]);
    assert_eq!(spec.group_for(&chosen[0].1).unwrap().unwrap(), group);
}

#[test]
fn no_name_chooses_every_cell() {
    let spec = Spec::parse(SPEC).unwrap();
    assert_eq!(positions(&spec.cells_named(&[]).unwrap()), [1, 2, 3, 4]);
}

#[test]
fn a_name_no_cell_has_is_refused_with_the_names_there_are() {
    let spec = Spec::parse(TWO_CELLS).unwrap();
    let error = spec
        .cells_named(&["host".to_string(), "nope".to_string()])
        .unwrap_err();
    match error {
        SpecError::NoSuchCell(name, known) => {
            assert_eq!(name, "nope");
            assert_eq!(known, ["guest", "host"]);
        }
        other => panic!("expected NoSuchCell, got {other:?}"),
    }
}

#[test]
fn an_env_name_is_a_variable_name() {
    for bad in ["\"1A\"", "\"A-B\"", "\"\""] {
        assert!(
            Spec::parse(&format!("{BASE}env = {{ {bad} = \"x\" }}\n")).is_err(),
            "{bad}"
        );
    }
}

#[test]
fn setup_env_returns_only_fixed_entries() {
    let spec = Spec::parse(&format!(
        "{BASE}setup = [\"./init.sh\"]\n[env]\nFIXED = \"yes\"\nESCAPED = \"{{{{lit}}}}\"\nPER_CELL = \"{{model}}\"\n[grid]\nmodel = [\"a\"]\n"
    ))
    .unwrap();
    assert_eq!(
        spec.setup_env(),
        vec![
            ("ESCAPED".to_string(), "{lit}".to_string()),
            ("FIXED".to_string(), "yes".to_string()),
        ]
    );
}

#[test]
fn conditions_from_unescapes_doubled_braces() {
    let spec = Spec::parse(&format!(
        "{BASE}[conditions_from]\nfmt = [\"git\", \"log\", \"-1\", \"--format={{{{H}}}}\"]\n"
    ))
    .unwrap();
    assert_eq!(
        &spec
            .conditions_from
            .iter()
            .find(|(k, _)| k == "fmt")
            .unwrap()
            .1,
        &vec![
            "git".to_string(),
            "log".to_string(),
            "-1".to_string(),
            "--format={H}".to_string(),
        ]
    );
}

#[test]
fn remaining_condition_name_clashes_are_refused() {
    for bad in [
        format!("{BASE}[digests]\nspec = \"file.bin\"\n"),
        format!("{BASE}[conditions]\nspec_sha256 = \"abc\"\n"),
        format!("{BASE}[conditions]\nspec_version = \"1\"\n"),
        format!("{BASE}[conditions_from]\nspec_sha256 = [\"echo\", \"x\"]\n"),
        "spec = 1\nmeasurement = \"m\"\ntimeout = \"5s\"\nrepeat = 1\n[digests]\nbin = \"a\"\n[[cell]]\nname = \"a\"\ncommand = [\"./a\"]\nconditions = { bin_sha256 = \"x\" }\n".to_string(),
        "spec = 1\nmeasurement = \"m\"\ntimeout = \"5s\"\nrepeat = 1\n[conditions_from]\nrev = [\"echo\", \"1\"]\n[[cell]]\nname = \"a\"\ncommand = [\"./a\"]\nconditions = { rev = \"x\" }\n".to_string(),
        "spec = 1\nmeasurement = \"m\"\ntimeout = \"5s\"\nrepeat = 1\ncopies = 2\n[[cell]]\nname = \"a\"\ncommand = [\"./a\"]\nconditions = { copies = \"2\" }\n".to_string(),
        "spec = 1\nmeasurement = \"m\"\ntimeout = \"5s\"\nrepeat = 1\n[[cell]]\nname = \"a\"\ncommand = [\"./a\"]\nconditions = { spec_sha256 = \"x\" }\n".to_string(),
    ] {
        assert!(Spec::parse(&bad).is_err(), "expected error for:\n{bad}");
    }
}

#[test]
fn has_command_detects_command_in_any_cell() {
    let svc = "[service]\ncommand = [\"./srv\"]\nready = \"http://127.0.0.1/health\"\nready_timeout = \"5s\"\n";
    let mixed = Spec::parse(&format!(
        "spec = 1\nmeasurement = \"m\"\ntimeout = \"5s\"\nrepeat = 1\n{svc}[[cell]]\nname = \"no_cmd\"\n[[cell]]\nname = \"with_cmd\"\ncommand = [\"./run\"]\n"
    ))
    .unwrap();
    assert!(mixed.has_command());

    let none = Spec::parse(&format!(
        "spec = 1\nmeasurement = \"m\"\ntimeout = \"5s\"\nrepeat = 1\n{svc}[[cell]]\nname = \"a\"\n[[cell]]\nname = \"b\"\n"
    ))
    .unwrap();
    assert!(!none.has_command());
}

#[test]
fn sha256_reader_matches_sha256_hex_across_multiple_chunks() {
    let data: Vec<u8> = (0..(150 * 1024)).map(|i| (i % 251) as u8).collect();
    let mut cursor = std::io::Cursor::new(&data);
    assert_eq!(sha256_reader(&mut cursor).unwrap(), sha256_hex(&data));
}

#[test]
fn multiple_validation_errors_are_reported_together() {
    let bad = r#"
spec = 2
measurement = "bad name"
command = ["./bench", "{missing}"]
timeout = "0s"
repeat = 0
"#;
    let error = Spec::parse(bad).unwrap_err();
    let msg = error.to_string();
    assert!(msg.contains("spec = 2"), "{msg}");
    assert!(msg.contains("measurement:"), "{msg}");
    assert!(msg.contains("repeat must be at least 1"), "{msg}");
    assert!(msg.contains("timeout '0s'"), "{msg}");
    assert!(msg.contains("{missing}"), "{msg}");
}

#[test]
fn http_table_deserialization_preserves_toml_location() {
    let bad = format!("{BASE}\n[http]\nurl = \"http://h.test\"\nunknown_field = 1\n");
    let error = Spec::parse(&bad).unwrap_err();
    let msg = error.to_string();
    assert!(msg.contains("unknown_field"), "{msg}");
    assert!(msg.contains("line "), "expected TOML line span in: {msg}");
}

#[test]
fn name_clash_and_url_braces_and_empty_stdout_messages_are_specific() {
    let clash = format!("{BASE}[conditions]\nbin_sha256 = \"x\"\n[digests]\nbin = \"file.bin\"\n");
    let err = Spec::parse(&clash).unwrap_err();
    let msg = err.to_string();
    assert!(
        msg.contains("defined as a condition by more than one section of the spec"),
        "{msg}"
    );

    let ready_brace = format!(
        "{BASE}[service]\ncommand = [\"srv\"]\nready = \"http://127.0.0.1/{{port}}\"\nready_timeout = \"5s\"\n"
    );
    let err = Spec::parse(&ready_brace).unwrap_err();
    assert!(
        matches!(&err, SpecError::Invalid(d) if d.contains("service.ready") && d.contains("placeholders")),
        "{err}"
    );

    let http_brace = "spec = 1\nmeasurement = \"m\"\ntimeout = \"5s\"\nrepeat = 1\n[http]\nurl = \"http://127.0.0.1/{host}/v1\"\n";
    let err = Spec::parse(http_brace).unwrap_err();
    assert!(
        matches!(&err, SpecError::Invalid(d) if d.contains("http.url") && d.contains("placeholders")),
        "{err}"
    );

    let spec = Spec::parse(&format!(
        "{BASE}[[observe]]\nname = \"peak\"\npointer = \"/peak\"\nunit = \"MiB\"\n"
    ))
    .unwrap();
    let empty_err = spec.read_observations(b"   \n").unwrap_err();
    assert!(
        empty_err.to_string().contains("standard output was empty"),
        "{empty_err}"
    );
    let non_json_err = spec.read_observations(b"plain text").unwrap_err();
    assert!(
        non_json_err.to_string().contains("its output is not JSON")
            && !non_json_err
                .to_string()
                .contains("standard output was empty"),
        "{non_json_err}"
    );
}

#[test]
fn multi_error_collection_covers_observe_prediction_and_env_with_field_paths() {
    let bad = r#"
spec = 1
measurement = "m"
command = ["./bench"]
timeout = "5s"
repeat = 1

[env]
"bad=key" = "v"

[[observe]]
name = "a peak"
pointer = "no_slash"
unit = "MiB"

[[prediction]]
name = "bad pred"
of = "peak"
command = []
value = "missing_slash"
unit = "MiB"
"#;
    let err = Spec::parse(bad).unwrap_err();
    let msg = err.to_string();
    assert!(msg.contains("env.bad=key"), "{msg}");
    assert!(msg.contains("observe[0].name"), "{msg}");
    assert!(msg.contains("observe[0] ('a peak').pointer"), "{msg}");
    assert!(msg.contains("prediction[0].name"), "{msg}");
    assert!(msg.contains("prediction[0] ('bad pred').command"), "{msg}");
    assert!(msg.contains("prediction[0] ('bad pred').value"), "{msg}");
}
