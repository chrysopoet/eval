//! A second consumer of Touchmark's public library interface.
use ledgerbook::domain::{Run, RunId};
use ledgerbook_json::{run_data_from_json, run_to_json};
use touchmark::{encode_public_key, sign, verify, Json};
use touchmark_aws_lc::{AwsLc, HybridKey};

const DOMAIN: &[u8] = b"ledgerbook-run-export-1\n";

fn signed_export(run: &Run, key: &HybridKey) -> Result<(String, Json), touchmark::Error> {
    let export = run_to_json(run).to_string();
    let signature = sign(key, DOMAIN, &Json::String(export.clone()))?;
    Ok((export, signature))
}

fn accepts(export: &str, signature: &Json, expected: &str) -> bool {
    verify(&AwsLc, DOMAIN, &Json::String(export.to_owned()), signature)
        .is_ok_and(|signer| signer == expected)
}

#[test]
fn a_fractional_observation_checks_only_as_exported_by_the_expected_signer() {
    let input = r#"{"measurement":"fixture","observations":[
        {"name":"elapsed","kind":"number","value":1.25,"unit":"ms","better":"lower"}
    ]}"#;
    let run = Run {
        id: RunId(7),
        data: run_data_from_json(input, 123).unwrap(),
    };
    let (key, _) = HybridKey::generate().unwrap();
    let (other, _) = HybridKey::generate().unwrap();
    let trusted = encode_public_key(&key);
    let (text, signature) = signed_export(&run, &key).unwrap();
    assert_eq!(signature["algorithm"], "id-MLDSA65-Ed25519-SHA512");
    let mut legacy = signature.clone();
    legacy["algorithm"] = Json::from("ed25519+ml-dsa-65");
    assert!(!accepts(&text, &legacy, &trusted));
    assert!(text.contains("1.25"));
    assert!(accepts(&text, &signature, &trusted));
    let changed = text.replace("1.25", "1.26");
    assert!(!accepts(&changed, &signature, &trusted));
    let (_, untrusted) = signed_export(&run, &other).unwrap();
    assert!(!accepts(&text, &untrusted, &trusted));
}
