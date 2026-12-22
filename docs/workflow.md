# Measurement workflow

## Background measurements

Check the spec from the directory in which you plan to run it. `spec check` reports the working directory, spec revision, ordering, original cell indices, group matches, hooks, service lifetime and limits. Environment values and command arguments after the executable are redacted. Keep public names, group labels and grid parameters free of private values. Line output can produce several rows per execution.

`spec run FILE --background` hands the checked revision and selection to a worker that acquires its own workspace hold before the launcher exits. `status JOB` reports starting, active, finished, interrupted or unknown. Each database has its own adjacent `.jobs` folder. Older shared `jobs` records have no reliable store identity and are excluded. Use the job's log and `list --batch ID` to identify incomplete work before rerunning a cell. Status reads only the final 8 KiB of a log and counts rows directly in SQLite.

With one disposable job, 10,000 rows and an 8 MiB log, three release runs per version gave median wall times of 23.276 ms (22.633–24.193) and 16.631 ms (15.507–18.205). Median peak memory went from 32.062 MiB (32.047–32.109) to 10.422 MiB (10.406–10.438). Ledgerbook batches `20261222T145543-ccae` and `20261222T145819-eb88` include process startup.

## Check the evidence

Add `--selection` to summary, report or compare to inspect resolved filters and counts. `--batch last` picks the newest batched run after filtering, breaking timestamp ties by greater run ID. Unbatched runs cannot win. Pin the returned ID for subsequent commands.

`summary --measurement m --require-coverage latency --expect-group a --expect-group b` requires each named group and explicit `completed=true` plus latency on every selected run. Repeat either flag. Missing evidence yields exit 3 with the result on stdout. Default summaries still include runs without a completion flag. Counts for missing observations and failed runs can overlap.

With `--selection`, compare and report against a baseline show effects (B minus A), sample sizes, units, direction, method, p-value and decision reason. Numeric groups can win on disjoint ranges even when p exceeds 0.05. Paired comparisons use the exact test alone for significance. `--require-not-worse` passes when the other side has no win, including ties and observations without a preferred direction. It does not establish equivalence. A tolerance can separately accept an otherwise losing effect.
