//! The documentation rules of principle 0007, checked on every test run: the main README is short and
//! links every component's README, every component has one, and the golden path of the main README
//! is run for real, so it cannot go stale unseen.

use std::fs;
use std::path::{Path, PathBuf};

/// The most lines the main README may have. The principle's guide is about 50; this is the limit.
const MAX_MAIN_README_LINES: usize = 60;

fn repository() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn main_readme() -> String {
    fs::read_to_string(repository().join("README.md")).expect("the main README")
}

/// The names of the component directories under `crates/`.
fn components() -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(repository().join("crates"))
        .expect("read crates/")
        .filter_map(Result::ok)
        .filter(|entry| entry.path().join("Cargo.toml").exists())
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

#[test]
fn the_main_readme_is_short() {
    let lines = main_readme().lines().count();
    assert!(
        lines <= MAX_MAIN_README_LINES,
        "the main README has {lines} lines; move detail to the README of the component that owns it"
    );
}

#[test]
fn every_component_has_a_readme_that_the_main_readme_links() {
    let main = main_readme();
    let names = components();
    assert!(names.len() >= 9, "found only {names:?}");
    for name in names {
        let readme = repository().join("crates").join(&name).join("README.md");
        let text = fs::read_to_string(&readme)
            .unwrap_or_else(|_| panic!("component {name} has no README.md"));
        assert!(
            text.trim().len() > 100,
            "the README of {name} is hardly written"
        );
        assert!(
            main.contains(&format!("(crates/{name}/README.md)")),
            "the main README does not link crates/{name}/README.md"
        );
    }
}

/// The text of the first `sh` block under the heading "Golden path". Only the Unix test runs it.
#[cfg(unix)]
fn golden_path() -> String {
    let readme = main_readme();
    let after_heading = readme
        .split("## Golden path")
        .nth(1)
        .expect("a 'Golden path' heading");
    let block = after_heading
        .split("```sh\n")
        .nth(1)
        .expect("an sh block under the heading");
    block
        .split("\n```")
        .next()
        .expect("the end of the block")
        .to_string()
}

#[cfg(unix)]
#[test]
fn the_golden_path_of_the_main_readme_runs() {
    use std::os::unix::fs::PermissionsExt;
    use std::process::{Command, Stdio};

    let root = std::env::temp_dir().join(format!("ledgerbook-golden-path-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(root.join("home")).unwrap();
    fs::create_dir_all(root.join("project")).unwrap();
    let root = fs::canonicalize(&root).unwrap();
    let (home, project) = (root.join("home"), root.join("project"));

    // The command of the example: it prints one run, as the README says every measurement does.
    let script = project.join("bench.sh");
    fs::write(
        &script,
        "#!/bin/sh\nprintf '%s' '{\"measurement\":\"cold-load\",\"observations\":[{\"name\":\"prompt_ms\",\"kind\":\"number\",\"value\":8944,\"unit\":\"ms\",\"better\":\"lower\"}]}'\n",
    )
    .unwrap();
    fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();

    // `ledgerbook` is on the PATH, as the README's last section makes it.
    let binary = Path::new(env!("CARGO_BIN_EXE_ledgerbook"));
    let bin_dir = binary.parent().expect("the binary's directory");
    let path = format!(
        "{}:{}",
        bin_dir.display(),
        std::env::var("PATH").unwrap_or_default()
    );

    let run = |script: &str| {
        Command::new("sh")
            .args(["-ec", script])
            .current_dir(&project)
            .env("HOME", &home)
            .env("PATH", &path)
            .env_remove("LEDGERBOOK_DB")
            .stdin(Stdio::null())
            .output()
            .expect("run sh")
    };

    // `workroom` is another product, whose command is not built here. Its line is done through its
    // library, which is what its command calls; the rest of the path runs as written.
    let path_text = golden_path();
    let mut script = Vec::new();
    for line in path_text.lines() {
        match line.strip_prefix("workroom init --name ") {
            Some(rest) => {
                let name = rest.split_whitespace().next().expect("a workspace name");
                let place = workroom_fs::Place {
                    home: home.clone(),
                    real_home: home.clone(),
                    working_dir: project.clone(),
                };
                workroom_fs::workroom(&place)
                    .create(name, &project, false)
                    .expect("create the workspace");
            }
            None => script.push(line),
        }
    }
    let output = run(&script.join("\n"));
    assert!(
        output.status.success(),
        "the golden path failed:\n{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let shown = String::from_utf8_lossy(&output.stdout);
    assert!(
        shown.contains("devstral") && shown.contains("qwen"),
        "the comparison names both groups:\n{shown}"
    );

    // Five recorded runs for each of the two cells.
    let listed = run("ledgerbook --json list");
    let value: serde_json::Value = serde_json::from_slice(&listed.stdout).expect("list is JSON");
    assert_eq!(value["runs"].as_array().map(Vec::len), Some(10));
    let _ = fs::remove_dir_all(&root);
}
