//! Separate statistical evidence from the optional acceptance rule.
use crate::render::{number_text, p_text, Answer};
use ledgerbook::domain::Direction;
use ledgerbook::summary::{GroupComparison, GroupSummary, Side, SIGNIFICANCE};
use ledgerbook_json::direction_name;
use serde_json::{json, Value as Json};
use std::fmt::Write;

/// Closed enum values for `selection.decisions[].method`.
pub const DECISION_METHODS: &[&str] =
    &["fisher_exact", "mann_whitney", "wilcoxon_signed_rank_exact"];

/// Closed enum values for `selection.decisions[].reason`.
pub const DECISION_REASONS: &[&str] = &[
    "no_preference",
    "tied_effect",
    "significant",
    "disjoint_ranges",
    "no_detected_winner",
];

/// Closed enum values for non-null `selection.decisions[].acceptance`.
pub const DECISION_ACCEPTANCES: &[&str] = &[
    "requirement_failed",
    "no_opposing_winner",
    "favoured",
    "within_tolerance",
];

struct Evidence<'a> {
    method: &'static str,
    unit: &'a str,
    direction: Direction,
    counts: [usize; 2],
    effect: f64,
    p: f64,
    winner: Option<Side>,
    disjoint: bool,
}

impl Evidence<'_> {
    fn append(&self, out: &mut Answer, a: &str, b: &str) {
        let winner = self.winner.map(|s| if s == Side::A { a } else { b });
        let reason = if self.direction == Direction::NoPreference {
            "no_preference"
        } else if self.effect == 0.0 {
            "tied_effect"
        } else if self.p <= SIGNIFICANCE {
            "significant"
        } else if self.disjoint {
            "disjoint_ranges"
        } else {
            "no_detected_winner"
        };
        let direction = direction_name(self.direction);
        match out {
            Answer::Text(text) => {
                let _ = writeln!(
                    text,
                    "{b} - {a}: {} {} ({direction}), {} n={}/{} p={} reason={reason}",
                    number_text(self.effect),
                    self.unit,
                    self.method,
                    self.counts[0],
                    self.counts[1],
                    p_text(self.p)
                );
            }
            Answer::Json(json) => {
                let row = json!({"a":a,"b":b,"method":self.method,"unit":self.unit,"direction":direction,
                    "n_a":self.counts[0],"n_b":self.counts[1],"effect":self.effect,"p_value":self.p,
                    "threshold":SIGNIFICANCE,"reason":reason,"winner":winner,"acceptance":null});
                if let Some(rows) = json["selection"]["decisions"].as_array_mut() {
                    rows.push(row);
                }
            }
        }
    }
}

pub fn compare(out: &mut Answer, a: &GroupSummary, b: &GroupSummary, test: &GroupComparison) {
    let evidence = match test {
        GroupComparison::Flags(f) => Evidence {
            method: "fisher_exact",
            unit: "percentage points",
            direction: Direction::HigherIsBetter,
            counts: [f.a.total, f.b.total],
            effect: f.difference,
            p: f.p_value,
            winner: f.larger,
            disjoint: false,
        },
        GroupComparison::Spread(s) => {
            let (unit, direction, counts) = match (&a.number, &b.number, &a.predicted, &b.predicted)
            {
                (Some(x), Some(y), _, _) => {
                    (x.unit.as_str(), x.better, [x.values.len(), y.values.len()])
                }
                (_, _, Some(x), Some(y)) => (
                    "percentage points",
                    Direction::LowerIsBetter,
                    [x.errors.len(), y.errors.len()],
                ),
                _ => return,
            };
            Evidence {
                method: "mann_whitney",
                unit,
                direction,
                counts,
                effect: s.comparison.difference,
                p: s.comparison.p_value,
                winner: s.better,
                disjoint: !s.comparison.within_spread,
            }
        }
    };
    evidence.append(out, &a.key, &b.key);
}

pub fn paired(out: &mut Answer, a: &str, b: &str, analysis: &ledgerbook::pairing::Analysis) {
    let test = &analysis.test;
    Evidence {
        method: "wilcoxon_signed_rank_exact",
        unit: &analysis.unit,
        direction: analysis.direction,
        counts: [test.pairs; 2],
        effect: test.median_difference,
        p: test.p_value,
        winner: test.better,
        disjoint: false,
    }
    .append(out, a, b);
}

pub fn acceptance(out: &mut Answer, group: &str, winner: Option<&str>, met: bool) {
    let reason = match (met, winner) {
        (false, _) => "requirement_failed",
        (true, None) => "no_opposing_winner",
        (true, Some(name)) if name == group => "favoured",
        (true, _) => "within_tolerance",
    };
    match out {
        Answer::Text(text) => {
            let _ = writeln!(text, "acceptance: {reason}");
            if reason == "no_opposing_winner" {
                text.push_str("No opposing winner was detected. Equivalence remains untested.\n");
            }
        }
        Answer::Json(json) => {
            if let Some(row) = json
                .get_mut("selection")
                .and_then(|s| s["decisions"].get_mut(0))
            {
                row["acceptance"] = Json::from(reason);
            }
        }
    }
}
