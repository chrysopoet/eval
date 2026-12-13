+++
id = "km72"
title = "Comparability is the library's answer"
date = 2026-12-04
needs = ["ezbt", "cyta"]
amends = ["cyta"]
supersedes = []

[[claims]]
id = "c1"
text = "A group with only text cannot be compared"
check = "test crates/ledgerbook/src/summary.rs::an_observation_carried_only_as_text_cannot_be_compared"
+++
# ADR km72: Comparability is the library's answer

## Context

[ADR cyta](../3-interfaces/cyta-compare-of-groups-with-no-figures.md) kept the command's check that a group has numbers or predictions before it compares, because the check is about what the command can compare. Two groups of flags were refused by the command with `not_numeric`, while the library, given the same groups, answered `mixed_kinds`, which describes a different situation.

The rule "a group can be compared when it has numbers or predictions" is a decision another caller needs. The principles say logic another caller would need belongs in the library, and that the command is an adapter that holds none. A library's errors also say what happened and carry no flag or command.

## Decision

- **`compare_groups` decides whether two groups can be compared.** A group with neither numbers nor predictions is refused as `not_numeric` (`SummaryError::NotNumeric`), whatever the other group holds. A group with no figures of any kind is still `no_figures`. Two groups that can be compared but of different kinds are still `mixed_kinds`.
- **The command checks only that the groups exist.** It then calls the library, and turns a refusal of a group that cannot be compared into its own `not_numeric` error, with the group's name and the number of runs that were left out.
- **The hint stays in the command.** The message says that those runs can be read with `--include-failed`, when there are any. The library's error carries no flag.
- **The command's output does not change:** the same code, the same exit code, and the same text for a group with no numbers or predictions.

## Consequences

**Positive**
- A library caller and the command give the same answer for the same groups.
- The command holds no rule that another caller would need.

**Negative**
- The library has one more error variant, `NotNumeric`, and the command's table has one more row for it.

## Alternatives considered

- **Keep the check in the command.** Simpler to read in the command, but another caller would disagree with it. Rejected.
- **Let the library report the left-out count.** It would need to say what the person should do, which is the command's job. Rejected.
