//! Changes one field at a time of a JSON document, so a schema and a parser can be checked against
//! each other: every change must be accepted by both or refused by both.

use serde_json::{json, Value as Json};

/// The values a field is changed to: wrong types, empty and malformed strings, and out-of-range
/// numbers.
pub fn replacements() -> Vec<Json> {
    vec![
        Json::Null,
        json!(""),
        json!("bad name!"),
        json!("  "),
        json!(1),
        json!(-2.5),
        json!(true),
        json!(["x"]),
        json!({"k": "v"}),
        json!({"k": 1}),
        json!("lower"),
        json!("up"),
        json!("ms"),
        json!("0s"),
    ]
}

/// Calls `check` once for each field change: the document with one field replaced, or removed, and
/// with one field added. `path` names the field changed. Changes that cannot be written in the
/// document's format are skipped by `check` returning `None`.
pub fn each_change(
    base: &Json,
    mut check: impl FnMut(&Json, &[String], &str) -> Option<()>,
) -> usize {
    let mut paths = Vec::new();
    collect_paths(base, &mut Vec::new(), &mut paths);
    let mut checked = 0;
    for path in &paths {
        for change in replacements() {
            let mut mutated = base.clone();
            set_at(&mut mutated, path, change);
            checked += check(&mutated, path, "replaced").map_or(0, |()| 1);
        }
        let mut removed = base.clone();
        remove_at(&mut removed, path);
        checked += check(&removed, path, "removed").map_or(0, |()| 1);
    }
    let mut extra = base.clone();
    if let Json::Object(map) = &mut extra {
        map.insert("colour".to_string(), json!("red"));
    }
    checked += check(&extra, &["colour".to_string()], "added").map_or(0, |()| 1);
    checked
}

fn collect_paths(value: &Json, prefix: &mut Vec<String>, out: &mut Vec<Vec<String>>) {
    match value {
        Json::Object(map) => {
            for (key, child) in map {
                prefix.push(key.clone());
                out.push(prefix.clone());
                collect_paths(child, prefix, out);
                prefix.pop();
            }
        }
        Json::Array(items) => {
            for (index, child) in items.iter().enumerate() {
                prefix.push(index.to_string());
                out.push(prefix.clone());
                collect_paths(child, prefix, out);
                prefix.pop();
            }
        }
        _ => {}
    }
}

fn set_at(value: &mut Json, path: &[String], new: Json) {
    let (last, parents) = path.split_last().expect("a path");
    let target = parents.iter().fold(value, |node, key| child(node, key));
    match target {
        Json::Object(map) => {
            map.insert(last.clone(), new);
        }
        Json::Array(items) => items[last.parse::<usize>().unwrap()] = new,
        _ => unreachable!(),
    }
}

fn remove_at(value: &mut Json, path: &[String]) {
    let (last, parents) = path.split_last().expect("a path");
    let target = parents.iter().fold(value, |node, key| child(node, key));
    match target {
        Json::Object(map) => {
            map.remove(last);
        }
        Json::Array(items) => {
            items.remove(last.parse::<usize>().unwrap());
        }
        _ => unreachable!(),
    }
}

fn child<'a>(node: &'a mut Json, key: &str) -> &'a mut Json {
    match node {
        Json::Object(map) => map.get_mut(key).unwrap(),
        Json::Array(items) => &mut items[key.parse::<usize>().unwrap()],
        _ => unreachable!(),
    }
}
