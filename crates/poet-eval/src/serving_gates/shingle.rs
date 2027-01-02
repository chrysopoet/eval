use std::collections::BTreeMap;

use super::ServingGateError;

/// Policy configuring repeated-shingle output loop detection.
#[derive(Debug, Clone, PartialEq)]
pub struct ShingleLoopPolicy {
    /// Number of consecutive normalized words per word shingle (default `8`).
    pub shingle_words: usize,
    /// Trip if any word shingle occurs at least this many times (default `3`).
    pub max_occurrences: usize,
    /// Trip if the fraction of repeated word shingles reaches this threshold (default `0.25`).
    pub max_repeated_shingle_ratio: f64,
    /// Minimum word count before `max_repeated_shingle_ratio` is enforced (default `32`).
    pub min_words_for_ratio: usize,
    /// Character window size for whitespace-free repetition detection (default `32`).
    pub char_shingle_len: usize,
    /// Trip if any character window occurs at least this many times in a dense run (default `4`).
    pub max_char_occurrences: usize,
}

impl Default for ShingleLoopPolicy {
    fn default() -> Self {
        Self {
            shingle_words: 8,
            max_occurrences: 3,
            max_repeated_shingle_ratio: 0.25,
            min_words_for_ratio: 32,
            char_shingle_len: 32,
            max_char_occurrences: 4,
        }
    }
}

impl ShingleLoopPolicy {
    /// Validates that shingle lengths and thresholds are well-formed.
    pub fn validate(&self) -> Result<(), ServingGateError> {
        if self.shingle_words < 2 {
            return Err(ServingGateError::InvalidPolicy(
                "shingle_words must be at least 2".into(),
            ));
        }
        if self.max_occurrences < 2 {
            return Err(ServingGateError::InvalidPolicy(
                "max_occurrences must be at least 2".into(),
            ));
        }
        if !self.max_repeated_shingle_ratio.is_finite()
            || !(0.0..=1.0).contains(&self.max_repeated_shingle_ratio)
        {
            return Err(ServingGateError::InvalidPolicy(
                "max_repeated_shingle_ratio must be finite and within [0.0, 1.0]".into(),
            ));
        }
        if self.char_shingle_len < 4 || self.max_char_occurrences < 2 {
            return Err(ServingGateError::InvalidPolicy(
                "char_shingle_len must be >= 4 and max_char_occurrences >= 2".into(),
            ));
        }
        Ok(())
    }
}

/// Diagnostic summary returned by [`analyze_shingle_loop`] and [`detect_shingle_loop`].
#[derive(Debug, Clone, PartialEq)]
pub struct ShingleLoopReport {
    /// Total normalized word count in the analyzed text.
    pub word_count: usize,
    /// Total word shingles extracted.
    pub total_word_shingles: usize,
    /// Maximum number of times any single word shingle appeared.
    pub max_word_shingle_occurrences: usize,
    /// Fraction of word shingles that repeated an earlier shingle (`0.0..=1.0`).
    pub repeated_word_shingle_ratio: f64,
    /// Most frequent word shingle observed, if any.
    pub top_word_shingle: Option<String>,
    /// Maximum occurrences observed for a non-overlapping character window.
    pub max_char_shingle_occurrences: usize,
    /// Most frequent character window observed, if any.
    pub top_char_shingle: Option<String>,
}

/// Computes shingle repetition diagnostics for `text` without failing.
pub fn analyze_shingle_loop(
    text: &str,
    policy: &ShingleLoopPolicy,
) -> Result<ShingleLoopReport, ServingGateError> {
    policy.validate()?;
    let words: Vec<String> = text
        .split_whitespace()
        .map(normalize_word_token)
        .filter(|w| !w.is_empty())
        .collect();
    let word_count = words.len();

    let mut total_word_shingles = 0usize;
    let mut repeated_word_shingles = 0usize;
    let mut max_word_occ = 0usize;
    let mut top_word: Option<String> = None;

    if words.len() >= policy.shingle_words {
        let mut counts: BTreeMap<String, usize> = BTreeMap::new();
        for window in words.windows(policy.shingle_words) {
            total_word_shingles += 1;
            let key = window.join(" ");
            let entry = counts.entry(key).or_insert(0);
            *entry += 1;
            if *entry > 1 {
                repeated_word_shingles += 1;
            }
            if *entry > max_word_occ {
                max_word_occ = *entry;
                top_word = Some(window.join(" "));
            }
        }
    }

    let repeated_ratio = if total_word_shingles > 0 {
        repeated_word_shingles as f64 / total_word_shingles as f64
    } else {
        0.0
    };

    // Character-level loop check catches whitespace-free loops (e.g., "aaaa..." or CJK loops).
    let chars: Vec<char> = text.chars().filter(|c| !c.is_whitespace()).collect();
    let mut max_char_occ = 0usize;
    let mut top_char: Option<String> = None;
    if chars.len() >= policy.char_shingle_len * policy.max_char_occurrences {
        let stride = (policy.char_shingle_len / 2).max(1);
        let mut char_counts: BTreeMap<String, usize> = BTreeMap::new();
        let mut idx = 0usize;
        while idx + policy.char_shingle_len <= chars.len() {
            let chunk: String = chars[idx..idx + policy.char_shingle_len].iter().collect();
            let entry = char_counts.entry(chunk.clone()).or_insert(0);
            *entry += 1;
            if *entry > max_char_occ {
                max_char_occ = *entry;
                top_char = Some(chunk);
            }
            idx += stride;
        }
    }

    Ok(ShingleLoopReport {
        word_count,
        total_word_shingles,
        max_word_shingle_occurrences: max_word_occ,
        repeated_word_shingle_ratio: repeated_ratio,
        top_word_shingle: top_word,
        max_char_shingle_occurrences: max_char_occ,
        top_char_shingle: top_char,
    })
}

/// Inspects `text` for degenerate output loops and fails closed with
/// [`ServingGateError::ShingleLoopDetected`] when any loop threshold is exceeded.
pub fn detect_shingle_loop(
    text: &str,
    policy: &ShingleLoopPolicy,
) -> Result<ShingleLoopReport, ServingGateError> {
    let report = analyze_shingle_loop(text, policy)?;
    if report.max_word_shingle_occurrences >= policy.max_occurrences {
        return Err(ServingGateError::ShingleLoopDetected {
            kind: "word_shingle_count",
            max_occurrences: report.max_word_shingle_occurrences,
            repeated_ratio: report.repeated_word_shingle_ratio,
            sample: report.top_word_shingle.clone().unwrap_or_default(),
        });
    }
    if report.word_count >= policy.min_words_for_ratio
        && report.total_word_shingles > 0
        && report.repeated_word_shingle_ratio >= policy.max_repeated_shingle_ratio
    {
        return Err(ServingGateError::ShingleLoopDetected {
            kind: "word_shingle_ratio",
            max_occurrences: report.max_word_shingle_occurrences,
            repeated_ratio: report.repeated_word_shingle_ratio,
            sample: report.top_word_shingle.clone().unwrap_or_default(),
        });
    }
    if report.max_char_shingle_occurrences >= policy.max_char_occurrences {
        return Err(ServingGateError::ShingleLoopDetected {
            kind: "char_shingle_count",
            max_occurrences: report.max_char_shingle_occurrences,
            repeated_ratio: report.repeated_word_shingle_ratio,
            sample: report.top_char_shingle.clone().unwrap_or_default(),
        });
    }
    Ok(report)
}

fn normalize_word_token(raw: &str) -> String {
    raw.trim_matches(|c: char| !c.is_alphanumeric())
        .to_ascii_lowercase()
}
