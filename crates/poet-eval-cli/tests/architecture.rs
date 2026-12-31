//! The dependency rule of principle 0004: dependencies point inward, and no crate depends on a
//! crate it must not know. Read from each crate's manifest, so the rule is checked on every test run.

use std::collections::BTreeSet;
use std::fs;
use std::path::PathBuf;

/// The poet-eval crates, and the crates of other products, each crate may depend on in its normal
/// `[dependencies]` section.
fn allowed(crate_name: &str) -> &'static [&'static str] {
    match crate_name {
        "poet-eval" => &[],
        "poet-eval-json" => &["poet-eval"],
        // The store of a project is in its workspace, which the core of poet-workspace gives (ADR tgwx).
        "poet-eval-sqlite" => &["poet-eval", "poet-eval-json", "poet-workspace"],
        // Programs are started through the core of poet-proc, another product (ADR 23x5).
        "poet-eval-run" => &["poet-proc", "poet-eval", "poet-eval-json"],
        "poet-eval-spec" => &["poet-eval"],
        // A stand-in for a product that depends on poet-eval: its tests do the using.
        "poet-eval-consumer" => &[],
        "poet-eval-http" => &["poet-eval-runner"],
        "poet-eval-runner" => &[
            "poet-proc",
            "poet-eval",
            "poet-eval-json",
            "poet-eval-run",
            "poet-eval-spec",
        ],
        "poet-eval-testkit" => &["poet-eval"],
        "poet-eval-cli" => &[
            "poet-proc",
            "poet-proc-process",
            "poet-eval",
            "poet-eval-json",
            "poet-eval-http",
            "poet-eval-run",
            "poet-eval-runner",
            "poet-eval-spec",
            "poet-eval-sqlite",
            "poet-workspace",
            "poet-workspace-fs",
        ],
        other => panic!("crate '{other}' has no dependency rule; add one with its ADR"),
    }
}

/// The poet-eval, poet-workspace and poet-proc crates named in a manifest's normal dependencies (not
/// dev-dependencies).
fn normal_dependencies(manifest: &str) -> BTreeSet<String> {
    let mut found = BTreeSet::new();
    let mut in_normal = false;
    for line in manifest.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            in_normal = line == "[dependencies]";
            continue;
        }
        if in_normal {
            let name = line.split(['=', '.', ' ']).next().unwrap_or("").trim();
            if name.starts_with("poet-eval")
                || name.starts_with("poet-workspace")
                || name.starts_with("poet-proc")
            {
                found.insert(name.to_string());
            }
        }
    }
    found
}

#[test]
fn every_poet_eval_crate_depends_only_on_its_allowed_crates() {
    let crates_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..");
    let mut checked = 0;
    for entry in fs::read_dir(&crates_dir).expect("read crates/") {
        let dir = entry.expect("crate directory").path();
        let manifest_path = dir.join("Cargo.toml");
        if !manifest_path.exists() {
            continue;
        }
        let name = dir.file_name().unwrap().to_string_lossy().into_owned();
        let manifest = fs::read_to_string(&manifest_path).expect("read manifest");
        let actual = normal_dependencies(&manifest);
        let expected: BTreeSet<String> = allowed(&name).iter().map(|s| s.to_string()).collect();
        assert_eq!(
            actual, expected,
            "{name} depends on crates its rule does not allow"
        );
        checked += 1;
    }
    assert_eq!(checked, 10, "every crate in crates/ must have a rule");
}
