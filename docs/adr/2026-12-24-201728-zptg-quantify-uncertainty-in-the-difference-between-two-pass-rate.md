+++
id = "chrysopoet/ledgerbook/zptg"
area = "quality"

[[claim]]
id = "c1"
text = "Reference examples including zero and perfect rates match published interval calculations within a stated tolerance."
check = "test crates/ledgerbook-consumer/tests/interval.rs::reference_intervals"
+++
# Quantify uncertainty in the difference between two pass rates

## Context

The work on “An interval for the difference of two pass rates” needs a clear condition for completion.

## Current State

Report the 95% independent Newcombe interval for B minus A in percentage points. Combine opposing Wilson score distances by quadrature without continuity correction. The library refuses empty or impossible counts. Text shows the limits alongside rates and the existing Fisher verdict. Preserve the closed JSON schema. The reference test checks examples to 1e-9 percentage points including zero and perfect rates. Dependence between runs invalidates the independent sampling assumption.

## Consequences

Reference examples including zero and perfect rates match published interval calculations within a stated tolerance.
