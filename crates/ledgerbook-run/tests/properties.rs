//! Properties of the line reader (ADR 0030), a parser of another program's output: any bytes, in
//! any pieces, never make it panic; each line is handed once and whole, wherever the pieces split
//! it; and its limits hold. The values are the same on every run.

use ledgerbook_run::{LineLimit, LineReader};
use ledgerbook_testkit::property;
use ledgerbook_testkit::proptest;
use ledgerbook_testkit::proptest::prelude::*;

/// What a reader hands for `output` cut at `cuts`, and the limit it names.
fn read(
    output: &[u8],
    cuts: &[usize],
    max_lines: usize,
    max_bytes: usize,
) -> (Vec<(usize, Vec<u8>)>, Option<LineLimit>) {
    let mut reader = LineReader::new(max_lines, max_bytes);
    let mut lines = Vec::new();
    let mut each = |number: usize, text: &[u8]| lines.push((number, text.to_vec()));
    let mut at = 0;
    let mut cuts: Vec<usize> = cuts.iter().map(|cut| cut % (output.len() + 1)).collect();
    cuts.sort_unstable();
    for cut in cuts {
        reader.feed(&output[at..cut.max(at)], &mut each);
        at = cut.max(at);
    }
    reader.feed(&output[at..], &mut each);
    let limit = reader.finish(&mut each);
    (lines, limit)
}

/// Lines of at most 20 bytes, with no newline in them, and something on each.
fn lines() -> impl Strategy<Value = Vec<String>> {
    proptest::collection::vec("[a-z0-9{}\":, ]{0,19}[a-z0-9{}]", 0..30)
}

/// Fuzz: any bytes, cut anywhere, are read without a panic, and never past the limits.
#[test]
fn any_output_is_read_without_a_panic_and_within_the_limits() {
    property(
        (
            proptest::collection::vec(any::<u8>(), 0..400),
            proptest::collection::vec(any::<usize>(), 0..8),
            1..20usize,
            1..40usize,
        ),
        |(output, cuts, max_lines, max_bytes)| {
            let (lines, limit) = read(&output, &cuts, max_lines, max_bytes);
            prop_assert!(lines.len() <= max_lines);
            prop_assert!(lines.iter().all(|(_, text)| text.len() <= max_bytes));
            prop_assert!(lines.windows(2).all(|pair| pair[0].0 < pair[1].0));
            if let Some(LineLimit::TooMany { limit }) = limit {
                prop_assert_eq!(lines.len(), limit);
            }
            Ok(())
        },
    );
}

/// Each line is handed exactly once, whole, with its number, wherever the output is cut, with or
/// without a final newline.
#[test]
fn each_line_is_handed_once_and_whole_wherever_it_is_cut() {
    property(
        (
            lines(),
            proptest::collection::vec(any::<usize>(), 0..8),
            any::<bool>(),
            any::<bool>(),
        ),
        |(lines, cuts, final_newline, crlf)| {
            let newline = if crlf { "\r\n" } else { "\n" };
            let mut output = lines.join(newline);
            if final_newline && !lines.is_empty() {
                output.push_str(newline);
            }
            let (read, limit) = read(output.as_bytes(), &cuts, 1000, 1000);
            let expected: Vec<(usize, Vec<u8>)> = lines
                .iter()
                .enumerate()
                .map(|(index, line)| (index + 1, line.as_bytes().to_vec()))
                .collect();
            prop_assert_eq!(read, expected);
            prop_assert_eq!(limit, None);
            Ok(())
        },
    );
}

/// A line over the limit stops the reading: the lines before it are handed, and the limit names it.
#[test]
fn a_line_over_the_limit_stops_the_reading_at_that_line() {
    property(
        (
            lines(),
            0..30usize,
            proptest::collection::vec(any::<usize>(), 0..8),
        ),
        |(mut lines, place, cuts)| {
            let place = place.min(lines.len());
            lines.insert(place, "x".repeat(21));
            let output = lines.join("\n");
            let (read, limit) = read(output.as_bytes(), &cuts, 1000, 20);
            prop_assert_eq!(read.len(), place);
            prop_assert_eq!(
                limit,
                Some(LineLimit::TooLong {
                    line: place + 1,
                    limit: 20
                })
            );
            Ok(())
        },
    );
}

/// The limit on lines holds: the first lines up to it are handed, and the limit is named only when
/// a line comes after them.
#[test]
fn the_limit_on_lines_holds() {
    property(
        (
            lines(),
            1..10usize,
            proptest::collection::vec(any::<usize>(), 0..8),
        ),
        |(lines, max, cuts)| {
            let output = lines.join("\n");
            let (read, limit) = read(output.as_bytes(), &cuts, max, 1000);
            prop_assert_eq!(read.len(), lines.len().min(max));
            let expected = (lines.len() > max).then_some(LineLimit::TooMany { limit: max });
            prop_assert_eq!(limit, expected);
            Ok(())
        },
    );
}
