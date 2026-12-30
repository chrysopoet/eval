//! Markdown table renderers for `report --markdown`.

use std::fmt::Write;

use ledgerbook::workflow::ReportRow;

use super::text::{numeric_report_cell, texts_text};

pub fn escape_markdown_cell(s: &str) -> String {
    s.replace('\\', "\\\\")
        .replace('|', "\\|")
        .replace(['\r', '\n'], " ")
}

pub fn report(rows: &[ReportRow], baseline: Option<&str>) -> String {
    if rows.iter().any(|r| r.summary.texts.is_some()) {
        text_report(rows, baseline)
    } else {
        numeric_report(rows, baseline)
    }
}

fn text_report(rows: &[ReportRow], baseline: Option<&str>) -> String {
    let mut text = String::new();
    let base = rows
        .iter()
        .find(|r| Some(r.summary.key.as_str()) == baseline);
    let head = baseline.map_or(String::new(), |b| {
        format!(" Against {} |", escape_markdown_cell(b))
    });
    let rule = if baseline.is_some() { "---|" } else { "" };
    let _ = writeln!(text, "| Group | n | Missing | Counts |{head}");
    let _ = writeln!(text, "|---|---|---|---|{rule}");
    for row in rows {
        let key = &row.summary.key;
        let counts = row.summary.texts.as_ref();
        let n = counts.map_or(0, |t| t.total);
        let values = counts.map_or_else(|| "values=-".to_owned(), texts_text);
        let missing = row.missing_texts();
        let against = base.map(|b| {
            if b.summary.key == *key {
                return "baseline";
            }
            match row.same_text_counts(b) {
                Some(true) => "same counts",
                Some(false) => "changed counts",
                None => "incomplete",
            }
        });
        let _ = write!(
            text,
            "| {} | {n} | {missing} | {} |",
            escape_markdown_cell(key),
            escape_markdown_cell(&values)
        );
        if let Some(label) = against {
            let _ = write!(text, " {label} |");
        }
        text.push('\n');
    }
    text
}

fn numeric_report(rows: &[ReportRow], baseline: Option<&str>) -> String {
    let mut text = String::new();
    let against_head = baseline.map_or(String::new(), |b| {
        format!(" Against {} |", escape_markdown_cell(b))
    });
    let against_rule = if baseline.is_some() { "---|" } else { "" };
    let _ = writeln!(
        text,
        "| Group | n | Median | Range | Unit |{against_head} Drift |"
    );
    let _ = writeln!(text, "|---|---|---|---|---|{against_rule}---|");
    for row in rows {
        let cell = numeric_report_cell(row, baseline);
        let against = if baseline.is_some() {
            format!(" {} |", escape_markdown_cell(&cell.against))
        } else {
            String::new()
        };
        let _ = writeln!(
            text,
            "| {} | {} | {} | {} | {} |{against} {} |",
            escape_markdown_cell(&cell.key),
            cell.n,
            cell.median,
            cell.range,
            escape_markdown_cell(&cell.unit),
            escape_markdown_cell(&cell.drift)
        );
    }
    text
}
