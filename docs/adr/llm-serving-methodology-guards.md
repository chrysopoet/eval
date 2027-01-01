+++
id = "chrysopoet/eval/llm-serving-methodology-guards"
area = "product"
needs = []

[[claim]]
id = "c1"
text = "poet-eval HTTP/LLM observers count tokens from server usage statistics or real tokenizers rather than SSE chunk counts, enforce unique-prefix cold vs warm prefill separation, and verify concurrent cN stream overlap."

[[claim]]
id = "c2"
text = "poet-eval provides reusable offline-verified grading gates for multi-depth needle retrieval, repeated-shingle loop detection, AC-vs-battery power-source rejection, and serialized neighboring-control acceptance with secondary-metric regression caps."
+++
# LLM-Serving Measurement Methodology Guards and Quality Gates

## Current State

`poet-eval` provides interleaved A/B execution, exact non-parametric verdicts, and HTTP/JSON-pointer observers. Practical local-LLM optimization studies (including Sybil Solutions `inference-optimisation-skill`) identify recurring serving measurement traps: SSE chunks carrying multiple tokens under MTP/speculative decoding, accidental prefix-cache hits masquerading as cold prefill, non-overlapping concurrent streams inflating aggregate tok/s, silent output loops, and battery/drift confounders.

## Rationale & Trade-offs

Porting these methodology guards directly into `poet-eval` preserves a single Rust measurement harness and SQLite ledger while blocking invalid serving claims at collection and grading time.

## Verification

- `c1`: delivered by `chrysopoet/eval/usage-stats-and-cold-prefill-observers` (offline observer unit and negative-control tests).
- `c2`: delivered by `chrysopoet/eval/serving-sanity-and-needle-gates` (positive and negative control checks for needle misses, shingle loops, battery transitions, and drift).
