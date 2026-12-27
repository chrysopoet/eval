# Measurement workflow

## Try a disposable measurement

Run from the product root on Unix with Ledgerbook and jq on PATH. The [example](../measurements/review/spec.toml) deliberately adds a short sleep to one group. It records fourteen executions and limits each to two seconds. Use a fresh directory so cleanup affects only the demo.

```sh
demo=$(mktemp -d)
export LEDGERBOOK_DB="$demo/demo.db"
ledgerbook store --json
ledgerbook spec check measurements/review/spec.toml --cell fast --cell slow
ledgerbook spec run measurements/review/spec.toml --cell fast --cell slow --background --json > "$demo/job.json"
job=$(jq -er .id "$demo/job.json")
ledgerbook status "$job"
```

Once status says finished with exit 0, pin its batch. Inspect the result on stdout even if the last command exits 3. This example asks for the delayed group to win, which normally fails the requirement.

```sh
batch=$(ledgerbook status "$job" --json | jq -er .batch)
ledgerbook summary --measurement review-demo --batch "$batch" --require-coverage wall_time --expect-group fast --expect-group slow
ledgerbook compare --measurement review-demo --batch "$batch" --observation wall_time --a fast --b slow --pair-by case --pair-coverage --selection --require-better slow --json > "$demo/verdict.json"
```

For failed or interrupted work inspect `ledgerbook list --batch "$batch" --all` and `ledgerbook show RUN_ID`. Check the job log and successful cases before retrying. `--cell` selects every matching grid entry. For a partially completed group, narrow a copy of the grid to the missing cases and check that copy first. A retry creates a new batch.

## Review and remove the demo

```sh
ledgerbook rm --batch "$batch" --measurement review-demo --dry-run --json > "$demo/remove.json"
jq . "$demo/remove.json"
```

After reviewing the IDs, use `ledgerbook rm --batch "$batch" --measurement review-demo --expect "$demo/remove.json" --yes --non-interactive`. Unset `LEDGERBOOK_DB` when done. The same preview applies to `tag --tag NAME` and `tag --tag NAME --remove`. Explicit IDs and batch members form a union. The measurement limits both. A changed selection requires a new preview.

Read `ledgerbook schema` before using closed validators. Version 2 publishes command inputs, constraints, exits and recovery fields. JSON mode keeps progress off stderr and includes up to 16 final progress lines of 1,024 characters each in `spec_run.progress_tail`. Look for `truncated` on lists and `drifted` on report rows. Exit 3 preserves the result on stdout and supplies a machine error on stderr.

## Background measurements

Check the spec from the directory in which you plan to run it. `spec check` reports the working directory, spec revision, ordering, original cell indices, group matches, hooks, service lifetime and limits. Environment values and command arguments after the executable are redacted. Keep public names, group labels and grid parameters free of private values. Line output can produce several rows per execution.

`spec run FILE --background` hands the checked revision and selection to a worker that acquires its own workspace hold before the launcher exits. `status JOB` reports starting, active, finished, interrupted or unknown. Each database has its own adjacent `.jobs` folder. Older shared `jobs` records have no reliable store identity and are excluded. Use the job's log and `list --batch ID` to identify incomplete work before rerunning a cell. Status reads only the final 8 KiB of a log and counts rows directly in SQLite.

With one disposable job, 10,000 rows and an 8 MiB log, three release runs per version gave median wall times of 23.276 ms (22.633–24.193) and 16.631 ms (15.507–18.205). Median peak memory went from 32.062 MiB (32.047–32.109) to 10.422 MiB (10.406–10.438). Ledgerbook batches `20261222T145543-ccae` and `20261222T145819-eb88` include process startup.

## Check the evidence

Add `--selection` to summary, report or compare to inspect resolved filters and counts. `--batch last` picks the newest batched run after filtering, breaking timestamp ties by greater run ID. Unbatched runs cannot win. Pin the returned ID for subsequent commands.

For categorical outcomes, use `ledgerbook report --measurement probe --observation outcome --baseline off`. Each group shows the number of values, missing observations and up to ten distinct texts with their counts. The comparison uses every count, so different sample sizes can change the result even when proportions match. A missing value or an empty sample on either side makes the comparison incomplete. Failed runs are excluded unless you add `--include-failed`. Use `--json` for the full counts.

`summary --measurement m --require-coverage latency --expect-group a --expect-group b` requires each named group and explicit `completed=true` plus latency on every selected run. Repeat either flag. Missing evidence yields exit 3 with the result on stdout. Default summaries still include runs without a completion flag. Counts for missing observations and failed runs can overlap.

With `--selection`, compare and report against a baseline show effects (B minus A), sample sizes, units, direction, method, p-value and decision reason. Numeric groups can win on disjoint ranges even when p exceeds 0.05. Paired comparisons use the exact test alone for significance. `--require-not-worse` passes when the other side has no win, including ties and observations without a preferred direction. It does not establish equivalence. A tolerance can separately accept an otherwise losing effect.
