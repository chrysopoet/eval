use ledgerbook_spec::replay::{Inputs, Manifest, Outcome};

fn script(observed: &[u8]) -> [&[u8]; 3] {
    let terminal: &[u8] = if observed == b"ok" { b"pass" } else { b"fail" };
    [b"read", observed, terminal]
}

#[test]
fn a_local_failure_replays_and_identifies_the_first_changed_event() {
    let inputs = Inputs {
        task: b"task-v1",
        world: b"snapshot",
        model: b"fixture",
        template: b"prompt",
        grants: b"read-only",
    };
    let failed = script(b"private-observation");
    let manifest = Manifest::capture(&inputs, &failed);
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("manifest.json");
    let json = serde_json::to_string(&manifest).unwrap();
    assert!(!json.contains("private-observation"));
    assert!(!json.contains("read-only"));
    std::fs::write(&path, json).unwrap();
    let saved: Manifest = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
    let replay = script(b"private-observation").map(Some);
    assert_eq!(saved.compare(Some(&inputs), &replay), Outcome::Match);
    let changed = script(b"ok").map(Some);
    assert_eq!(saved.compare(Some(&inputs), &changed), Outcome::Diverged(1));
    assert_eq!(
        saved.compare(Some(&inputs), &replay[..2]),
        Outcome::Diverged(2)
    );
    let mut reordered = replay;
    reordered.swap(0, 1);
    assert_eq!(
        saved.compare(Some(&inputs), &reordered),
        Outcome::Diverged(0)
    );
    let mut missing = replay;
    missing[1] = None;
    assert_eq!(saved.compare(Some(&inputs), &missing), Outcome::Incomplete);
    assert_eq!(saved.compare(None, &replay), Outcome::Incomplete);
    let revoked = Inputs {
        grants: b"none",
        ..inputs
    };
    assert_eq!(
        saved.compare(Some(&revoked), &replay),
        Outcome::InputsChanged
    );
}
