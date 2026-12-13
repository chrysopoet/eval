+++
id = "jmnq"
title = "Many runs per command, and pass-rate comparison"
date = 2026-12-07
needs = ["um53", "ezbt", "km72", "z86k", "qwvm"]
amends = ["um53", "km72", "z86k"]
supersedes = []

[[claims]]
id = "c1"
text = "output = \"lines\" records each JSON line as one run, and a line that is not a run does not pass"
check = "test crates/ledgerbook-runner/src/lib.rs::a_line_that_is_not_a_run_does_not_pass_and_names_its_number_and_the_next_are_read"

[[claims]]
id = "c2"
text = "Each line is recorded as it is read, so an interrupted command keeps its earlier runs"
check = "test crates/ledgerbook-runner/src/lib.rs::each_line_is_recorded_as_a_run_as_soon_as_it_is_read"

[[claims]]
id = "c3"
text = "A failed execution keeps its runs and adds one that did not pass"
check = "test crates/ledgerbook-runner/src/lib.rs::a_failed_execution_keeps_its_runs_and_adds_one_that_did_not_pass"

[[claims]]
id = "c4"
text = "output = \"lines\" is refused with copies, service, http or a prediction"
check = "test crates/ledgerbook-cli/tests/cli.rs::spec_check_refuses_lines_with_copies_a_service_http_or_a_prediction"

[[claims]]
id = "c5"
text = "compare judges flags by counts and Fisher's exact p-value"
check = "test crates/ledgerbook/src/summary.rs::the_exact_test_gives_the_tea_tasting_p_value"
+++
# ADR jmnq: Many runs per command, and pass-rate comparison

## Context

Another product measured two ways of running the same agent, over a set of cases with a large model, and asked whether one passes less often than the other. Two things in ledgerbook stood in the way, and the work went outside ledgerbook because of them.

**One execution is one run.** The tool that runs the cases loads a large model when it starts, then runs every case several times. A spec records what a command prints as one run, so the whole set became one run per path. Each group held one pass rate, and `summary` and `compare` need many runs in a group to say anything about its spread. The sixty individual results stayed in the tool's own report file, and were read by hand. Recording each one as a run with a spec means starting the tool, and loading the model, sixty times.

**`compare` cannot judge a pass rate.** It refuses a group of flags (`not_numeric`, [ADR km72](../2-design/km72-comparable-is-the-libraries-answer.md)). For numbers it says a difference is noise when the groups' ranges overlap. A pass rate is a count of passes out of a count of runs, and its noise depends on that count. Of 60 runs each, 60 passes against 56 is a gap of 6.7 points. By Fisher's exact test, two-sided, it has p = 0.119: not clearly more than chance. Nothing in ledgerbook could say so, and the answer was worked out by hand.

### The field

| Tool | What it does for this | Where it stops |
|---|---|---|
| [benchstat](https://pkg.go.dev/golang.org/x/perf/cmd/benchstat) (Go) | Reads one result line per run from `go test -bench` output. Compares each benchmark's groups with the Mann-Whitney U test at α = 0.05, prints `p` and `n` beside the difference, and `~` when there is no significant difference. Recommends at least 10 runs | Its examples are timings. Its rank test is meant for results that take many values, and a pass or fail has two |
| [Inspect AI](https://inspect.aisi.org.uk/reference/inspect_ai.html) | `epochs` repeats each sample, and its log keeps each sample's result and the scorer's verdict | A framework for evaluating models. Whether it runs arbitrary commands over a grid of conditions, or compares two groups of results, was not checked |
| hyperfine, lm-evaluation-harness, promptfoo | Not checked | |

From benchstat's documentation, read for this ADR: the two ideas that fit. A command's output may hold many results, one to a line, and a comparison says its sample sizes and its p-value, never only "different". ledgerbook adds what benchstat has no place for: results of any kind in one store, with the grid, the conditions and the batch of the run that made them.

This ADR claims no advantage over the tools above. It removes a gap that sent a measurement outside the product.

## Decision

### A command may print many runs

- **A spec may set `output = "lines"`.** The default is `"one"`, which is ADR um53 as it is. With `"lines"` the command prints JSON Lines on its standard output: one JSON document on each non-empty line.
- **Each line is read as the command's output is read today:** as a run ([ADR um53](um53-spec-and-runner.md)), or, with `[[observe]]`, as any JSON read by the entries ([ADR z86k](z86k-observations-read-from-a-commands-json.md)). Each line is recorded as one run of the cell, with the cell's group and conditions and the batch's id. A line's `recorded_at_ms` is the time the line was read, unless the line gives its own.
- **A line is recorded when it is read,** so a command that is interrupted, killed or timed out keeps the runs it had printed, as Ctrl-C keeps what was recorded.
- **A line passes** as an output does: its JSON is valid and every entry's pointer finds a value of its kind. A line that is not valid JSON is recorded as a run that did not pass, naming the line's number, and the lines after it are still read.
- **A failed execution is never a gap.** When the command exits with a code other than 0, or runs past its time limit, one more run is recorded as not passed, with the reason. The runs before it stay.
- **`repeat` and `warmup` count executions of the command,** as they do now. Lines of a warm-up execution are not recorded. `prepare` and `cleanup` run once for each execution, not for each line.
- **The process's own time and memory are not recorded for a line.** `wall_time` and `peak_memory` belong to the process, and they are not true of one of its runs. A command that wants a time for each run prints it as an observation of its own.
- **There is a limit:** 10,000 lines for each execution, and a line of at most 1 MiB. A command that goes past either stops being read and gets the run that did not pass above, with the limit named. It is in `schema`.
- **`spec check` refuses `"lines"` with `copies`, `service`, `http` or a `[[prediction]]`** (`spec_invalid`, naming both): each of those gives meaning to one execution, one run.
- **`schema` describes `output`.** `ledgerbook-spec` reads it and `ledgerbook-runner` reads the lines, so a product that uses the libraries gets the same runs. The command adapter hands each line to the runner as it comes.

### `compare` judges groups of flags

- **`compare` accepts a flag observation,** `passed` included. For each group it takes the runs for which the flag is true and the runs it was read from, as `summary` shows them today (`passed=14/15`). It gives both counts and rates, the difference in percentage points, and the p-value of Fisher's exact test, two-sided: the chance, if the two groups share one rate, of a split as uneven as this one or more.
- **The verdict** is `within the noise` when p is above 0.05, and otherwise says which group has the larger share of true. The p-value is always printed, so a reader can judge a result near the line. The 0.05 is benchstat's default; there is no flag to change it.
- **There is no minimum number of runs.** The test is exact for any count. A group of three cannot reach p below 0.05 against another of three, and the verdict says so correctly.
- **Which runs are read** is ADR ezbt's: runs that failed are left out of every flag but `passed`, which is read over every run, and `--include-failed` reads them all.
- **Two groups of different kinds,** a flag and a number, are still refused as `mixed_kinds`. A group with neither flags, numbers nor predictions still has `no_figures`. The refusal `not_numeric` is kept for what cannot be compared at all: a group of texts.
- **The rule is the library's,** in the function that compares groups ([ADR km72](../2-design/km72-comparable-is-the-libraries-answer.md)). The command prints it. `--json` gives `kind`, the counts, the rates, the difference and `p_value`, described by `schema` and snapshot-tested. This changes the output of `compare` for flags, which used to be an error.
- **No dependency is added.** The test needs the logarithms of factorials, a few lines of code.

### How it is checked

- **Unit, in the core:** the exact test against the tea-tasting table (3 of 4 against 1 of 4, p = 34/70) and against 56 of 60 with 60 of 60 (p = 0.119), both worked out from the definition; the test is symmetric in its groups, p is 1 for two equal counts, and never outside 0 to 1.
- **Property and fuzz, for the line reader** (a parser of another program's output): any bytes on standard output never panic it; each valid line is exactly one run; a line without a final newline is read; a line over the limit stops the read; the limit on lines holds.
- **Library, as another product would call it, in `ledgerbook-consumer`:** a spec with `"lines"` runs with a fake command that prints known lines, records one run for each, keeps them when the command is killed in the middle, and records the run that did not pass for a bad exit; `compare_groups` of two groups of flags gives the counts and the p-value.
- **The command, end to end:** a shell script that prints lines; `spec check` refuses `"lines"` with each of `copies`, `service`, `http` and a prediction; `compare` on flags, in text and `--json`, with the schema's snapshot updated in the same change.
- All of these are in the local 5-minute group.

## Consequences

**Positive**
- A tool that runs many cases in one process is measured with one spec, one model load and one run for each case, and `summary` and `compare` have a spread to read.
- A pass rate is compared with its counts and its chance, not by eye. The question that was answered by hand is answered by `compare`.
- A command that crashes in the middle keeps what it had printed.

**Negative**
- The test treats each run as independent. Runs of one case are not: the same case, run again, tends to give the same result, so the p-value is smaller than the evidence deserves. `compare` gives the counts beside it, and the limit is stated here and in the command's help. A comparison that pairs runs by their case is left open below.
- A many-run command has no wall time or peak memory in the store. A measurement that needs them for the whole command keeps a second spec with `output = "one"`.
- A spec with `"lines"` cannot also use copies or predictions.

## Alternatives considered

- **One run for each tool start, by a grid over the case and the repeat.** Works today without a change. Rejected: it starts the tool, and loads its model, once for each run, and the cost of that multiplies by the number of runs. Not measured here, since the multiplier alone rules it out for large models.
- **The tool records its runs through ledgerbook's libraries.** The libraries allow it, and a product should be used that way. Rejected for this: the tool would own the group, the conditions and the batch, which the spec owns, and the grid and the order of cells would not apply to its runs. It is a second way to make the same measurement.
- **`record` reads lines as well.** Compatible with this decision and useful. Left for when a result already in hand needs it; it is not needed to close this gap.
- **A rank test (Mann-Whitney), as benchstat uses.** Rejected for flags: a pass or fail has two values, so almost every pair of results is tied, and ranks carry little. The exact test on counts is made for this.
- **A chi-squared test.** Rejected: it is an approximation that fails when a count is small, and a failure count of 0 to 5 is the usual case here.
- **An interval for the difference** (Wilson, Newcombe). It gives the size of the difference, which the test does not. Left for later: the counts and the rates are already shown, and the verdict must be one answer.
- **A flag for the threshold.** Rejected for now, as ADR qwvm rejects a threshold on size: any number is arbitrary, and the p-value is printed for the reader to judge.
