+++
id = "chrysopoet/eval/tokenizer-invariant-bpb-and-centered-core"
area = "interfaces"
needs = ["chrysopoet/eval/summary-and-compare"]

[[claim]]
id = "c1"
text = "poet-eval supports raw-byte tokenizer-invariant bits_per_byte (counting exact raw target bytes without lossy UTF-8 U+FFFD inflation and masking special/ignored tokens) and baseline-centered CORE scoring ((acc - random) / (1 - random)) with explicit continuation whitespace-boundary guards for apples-to-apples cross-tokenizer evaluation."
+++
# Tokenizer-Invariant Bits-Per-Byte and Baseline-Centered CORE Evaluation Metrics

## Current State

Planned (`2027-01-02`, horizon `later`), informed by `karpathy/nanochat` (`nanochat/loss_eval.py`, raw-byte UTF-8 fix `2ce972a`, and `nanochat/core_eval.py`):

- Comparing per-token NLL or raw token counts across models with different tokenizers (Qwen, Llama, Gemma) or measuring `poet-filter` / context-compression effectiveness introduces tokenizer-length bias.
- Adding a raw-byte `bits_per_byte` metric (`total_nats / (ln(2) * total_raw_bytes)`, masking `token_bytes == 0` special/ignored tokens and avoiding lossy UTF-8 replacement inflation on bytes `>= 0x80`) plus DCLM-style baseline-centered `CORE` aggregation (`(acc - random) / (1 - random)`) gives `poet-eval` tokenizer-independent comparison primitives.

## Verification

- `c1`: delivered by `chrysopoet/eval/add-raw-byte-bpb-and-centered-core-metrics`; offline unit tests verify exact hand-computed `bpb`, non-UTF-8 raw byte accounting, special-token masking, centered `CORE` edge cases (chance = 0.0, perfect = 1.0), and whitespace-boundary continuation invariance.
