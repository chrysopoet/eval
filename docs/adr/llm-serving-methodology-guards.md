+++
id = "chrysopoet/eval/llm-serving-methodology-guards"
area = "product"
needs = []

[[claim]]
id = "c1"
text = "poet-eval HTTP/LLM observers count tokens from server usage statistics or real tokenizers rather than SSE chunk counts, enforce unique-prefix cold vs warm prefill separation, and verify concurrent cN stream overlap."
check = "command cargo test --quiet --manifest-path Cargo.toml -p poet-eval serving::tests && cargo test --quiet --manifest-path Cargo.toml -p poet-eval-runner llm::tests && cargo test --quiet --manifest-path Cargo.toml -p poet-eval-consumer --test serving"

[[claim]]
id = "c2"
text = "poet-eval provides reusable offline-verified grading gates for multi-depth needle retrieval, repeated-shingle loop detection, AC-vs-battery power-source rejection, and serialized neighboring-control acceptance with secondary-metric regression caps."
check = "command cargo test --quiet --manifest-path Cargo.toml -p poet-eval serving_gates::tests && cargo test --quiet --manifest-path Cargo.toml -p poet-eval-consumer --test serving_gates"
+++
# LLM-Serving Measurement Methodology Guards and Quality Gates

## Current State

`poet-eval` provides interleaved A/B execution, exact non-parametric verdicts, and HTTP/JSON-pointer observers. Practical local-LLM optimization studies (including Sybil Solutions `inference-optimisation-skill`) identify recurring serving measurement traps: SSE chunks carrying multiple tokens under MTP/speculative decoding, accidental prefix-cache hits masquerading as cold prefill, non-overlapping concurrent streams inflating aggregate tok/s, silent output loops, and battery/drift confounders.

- **Token accounting, cold/warm prefill, and concurrent `cN` overlap (`c1`, implemented):**
  - `poet-eval::serving` (zero external dependencies) implements `TokenSource` (`ServerUsage` / `Tokenizer`, excluding SSE chunk fallback by construction), `ColdPrefixGenerator` + `PrefillPolicy` (rejecting duplicate cold prefixes and `cached_tokens > max_cold_cached_tokens`, while separating `cold_prefill_tok_s` from `warm_prefill_tok_s`), and `verify_concurrent` (exact sweep-line check across both `[start_ns, finish_ns]` request overlap and `[first_token_ns, finish_ns]` active decode overlap, computing `total_completion_tokens / (last_finish - first_start)`).
  - `poet-eval-http` implements `HttpClient::send_streaming` for constant-memory chunk streaming with per-chunk arrival timestamps, and `poet-eval-runner::llm` provides pre-timing cold-prefix injection (`prepare_llm_request`), incremental SSE/JSON parsing (`SseAccumulator`, `observe_llm_request`), and barrier-synchronized `cN` execution (`observe_concurrent_llm`).
  - `StreamMetrics::to_run_data` and `ConcurrentAggregate::to_run_data` emit validated `RunData` records that persist directly into `poet-eval-sqlite` batches.
- **Sanity, multi-depth needle, power-source, and neighboring-control gates (`c2`, implemented):**
  - `poet-eval::serving_gates` (zero external dependencies) implements unique-code 3-depth needle haystack generation and exact isolated-code grading (`NeedleSuiteGenerator`, `grade_needle_suite`), word and character repeated-shingle loop detection (`detect_shingle_loop`), response sanity/truncation rejection (`check_response_sanity`), AC-vs-battery and mid-run transition/thermal confounder refusal (`check_power_snapshots`, plus offline macOS `pmset` and Linux `sysfs` parsers), and serialized `control -> candidate -> control` neighboring-control acceptance with drift and secondary-metric regression caps (`evaluate_neighbor_triad`).
  - `poet-eval-runner::llm` captures `finish_reason` from streaming SSE and JSON replies (`ObservedLlmReply::to_response_sample`) and provides `observe_needle_suite` for end-to-end cold-prefill needle grading over HTTP/SSE.
  - `NeedleSuiteVerdict::to_run_data` and `NeighborTriadVerdict::to_run_data` persist validated gate verdicts directly into `poet-eval-sqlite`.

## Rationale & Trade-offs

Porting these methodology guards directly into `poet-eval` preserves a single Rust measurement harness and SQLite ledger while blocking invalid serving claims at collection and grading time. Checking active decode overlap (`[first_token_ns, finish_ns]`) in addition to request-level overlap catches inference servers that accept `N` HTTP connections simultaneously yet silently serialize generation behind fewer slots (e.g., `-np 1`).

## Verification

- `c1`: verified by offline unit and negative-control tests in `crates/poet-eval/src/serving.rs`, `crates/poet-eval-runner/src/llm.rs`, and end-to-end local HTTP/SSE + SQLite tests in `crates/poet-eval-consumer/tests/serving.rs`.
- `c2`: verified by offline positive and negative control tests in `crates/poet-eval/src/serving_gates.rs` and end-to-end HTTP/SSE + SQLite tests in `crates/poet-eval-consumer/tests/serving_gates.rs`.
