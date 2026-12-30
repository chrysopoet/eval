+++
id = "chrysopoet/ledgerbook/q367"
area = "data"
needs = ["chrysopoet/ledgerbook/bdbx"]

[[claim]]
id = "c1"
text = "A stream preserves elapsed time, first output, counter basis and absent readings through cancellation."
check = "test crates/ledgerbook-consumer/tests/prompt.rs::observe_stream"

[[claim]]
id = "c2"
text = "A numeric attempt reconciles step totals separately from operations and exposes gaps and contradictions."
check = "test crates/ledgerbook-consumer/tests/prompt.rs::reconcile_steps"
+++
# Reconcile numeric stream observations by model step

## Context

The December 2026 coding harness comparison needs prompt reuse and time to
first output. One generation can produce several tool calls, no tool calls
or an interrupted response. Providers may count either all prompt tokens
or just the newly evaluated portion.

## Current State

Accept numeric stream events in the core. Give each generation a dense
ordinal within its attempt. Count the first nonempty fragment including
reasoning and tool arguments. A zero delay is observed immediately. No
output leaves the delay unknown. Keep cancelled and failed steps.

Declare the prompt basis and count reasoning as part of generation.
Reconcile measured sums against independent totals. A positive prompt
with zero reuse after step zero counts as a full reread. Missing steps
invalidate sums. Missing counters invalidate their own sums without
inventing a distribution. Check tool parents separately from inference
counts. Reject duplicate IDs, impossible references, counter overflow and
contradictory totals.

## Consequences

No transcript is required. The observer has no provider dependencies and
does not change storage. Dividing totals across tools would overcount
multi-call turns and discard turns without tools. Treating absent cache
readings as zero would overstate full rereads.
