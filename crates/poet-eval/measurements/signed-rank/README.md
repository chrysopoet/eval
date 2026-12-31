# Signed rank

Exercise the signed-rank calculation across pair counts. Check results against the reference cases before comparing cost.

From the package root, check the Rust targets with `cargo check --offline --example signed_rank`.

From the repository root validate the spec with `poet-eval spec check crates/poet-eval/measurements/signed-rank/spec.toml`. Review inputs and limits before running. Keep run data in poet-eval.
