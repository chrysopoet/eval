//! Template parsing, placeholder substitution, timeout parsing, and scalar syntax checks.

use std::collections::BTreeMap;
use std::time::Duration;

use ledgerbook::domain::check_name;

use crate::{Cell, SpecError};

/// How a template holds a brace of its own, said by every error about a brace.
pub(crate) const LITERAL_BRACE: &str = "a literal brace is written {{ or }}";

/// A piece of a template: fixed text, or a placeholder for a grid parameter.
#[derive(Debug, Clone, PartialEq)]
enum Part {
    Text(String),
    Param(String),
}

/// A string with `{name}` placeholders, such as a command argument or a group.
#[derive(Debug, Clone, PartialEq)]
pub struct Template(Vec<Part>);

impl Template {
    /// The placeholders the template names, in order.
    pub(crate) fn params(&self) -> impl Iterator<Item = &str> {
        self.0.iter().filter_map(|part| match part {
            Part::Param(name) => Some(name.as_str()),
            Part::Text(_) => None,
        })
    }

    /// The text of a template with no placeholders.
    pub(crate) fn fixed(&self) -> Option<String> {
        self.0
            .iter()
            .try_fold(String::new(), |mut text, part| match part {
                Part::Text(fixed) => {
                    text.push_str(fixed);
                    Some(text)
                }
                Part::Param(_) => None,
            })
    }

    pub(crate) fn fill(&self, cell: &Cell) -> Result<String, SpecError> {
        let mut text = String::new();
        for part in &self.0 {
            match part {
                Part::Text(fixed) => text.push_str(fixed),
                Part::Param(name) => text.push_str(&cell.value(name)?.render()),
            }
        }
        Ok(text)
    }
}

/// Parses `{name}` placeholders and `{{`, `}}` escapes.
pub(crate) fn template(text: &str) -> Result<Template, SpecError> {
    let mut parts = Vec::new();
    let mut fixed = String::new();
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '{' if chars.peek() == Some(&'{') => {
                chars.next();
                fixed.push('{');
            }
            '}' if chars.peek() == Some(&'}') => {
                chars.next();
                fixed.push('}');
            }
            '{' => {
                let mut name = String::new();
                loop {
                    match chars.next() {
                        Some('}') => break,
                        Some(next) => name.push(next),
                        None => {
                            return Err(SpecError::Invalid(format!(
                                "'{text}' has a '{{' without its '}}'; {LITERAL_BRACE}"
                            )))
                        }
                    }
                }
                check_name(&name).map_err(|_| {
                    SpecError::Invalid(format!(
                        "'{{{name}}}' is not a placeholder name; {LITERAL_BRACE}"
                    ))
                })?;
                if !fixed.is_empty() {
                    parts.push(Part::Text(std::mem::take(&mut fixed)));
                }
                parts.push(Part::Param(name));
            }
            '}' => {
                return Err(SpecError::Invalid(format!(
                    "'{text}' has a '}}' without its '{{'; {LITERAL_BRACE}"
                )))
            }
            other => fixed.push(other),
        }
    }
    if !fixed.is_empty() {
        parts.push(Part::Text(fixed));
    }
    Ok(Template(parts))
}

pub(crate) fn template_in(field: &str, text: &str) -> Result<Template, SpecError> {
    template(text).map_err(|error| match error {
        SpecError::Invalid(detail) => SpecError::Invalid(format!("{field}: {detail}")),
        other => other,
    })
}

pub(crate) fn templates_in(
    field: &str,
    arguments: &[String],
    errors: &mut Vec<SpecError>,
) -> Option<Vec<Template>> {
    let mut parsed = Vec::with_capacity(arguments.len());
    let mut ok = true;
    for (index, argument) in arguments.iter().enumerate() {
        match template_in(&format!("{field}[{index}]"), argument) {
            Ok(item) => parsed.push(item),
            Err(error) => {
                errors.push(error);
                ok = false;
            }
        }
    }
    ok.then_some(parsed)
}

/// The variables of an `env` table: a name of letters, digits and `_` that does not start with a
/// digit, and a value that may hold placeholders.
pub(crate) fn env_entries_in(
    field: &str,
    env: &BTreeMap<String, String>,
    errors: &mut Vec<SpecError>,
) -> Vec<(String, Template)> {
    let mut checked = Vec::with_capacity(env.len());
    for (name, value) in env {
        let well_formed = !name.is_empty()
            && !name.starts_with(|c: char| c.is_ascii_digit())
            && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
        if !well_formed {
            errors.push(SpecError::Invalid(format!(
                "{field}.{name}: '{name}' is not a variable name (letters, digits and _, not first a digit)"
            )));
            continue;
        }
        match template_in(&format!("{field}.{name}"), value) {
            Ok(parsed) => checked.push((name.clone(), parsed)),
            Err(error) => errors.push(error),
        }
    }
    checked
}

/// A JSON Pointer (RFC 6901): empty, for the whole document, or `/` and a path, in which `~` is
/// only written `~0` or `~1`.
pub(crate) fn is_pointer(text: &str) -> bool {
    if !(text.is_empty() || text.starts_with('/')) {
        return false;
    }
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        if c == '~' && !matches!(chars.next(), Some('0' | '1')) {
            return false;
        }
    }
    true
}

/// A URL the runner requests: `http://` or `https://`, a host after it, no white space, and no
/// `{` or `}` placeholders (URLs are literal).
pub(crate) fn check_url(field: &str, url: &str) -> Result<(), SpecError> {
    if url.contains('{') || url.contains('}') {
        return Err(SpecError::Invalid(format!(
            "{field} '{url}' must be a literal URL without '{{' or '}}' placeholders"
        )));
    }
    let rest = url
        .strip_prefix("http://")
        .or_else(|| url.strip_prefix("https://"));
    match rest {
        Some(rest) if !rest.is_empty() && !url.chars().any(char::is_whitespace) => Ok(()),
        _ => Err(SpecError::Invalid(format!(
            "{field} '{url}' must be an http:// or https:// URL without spaces"
        ))),
    }
}

/// A value an HTTP header can carry as it is: printable ASCII, with no space at either end.
pub(crate) fn is_header_value(text: &str) -> bool {
    !text.is_empty()
        && text.bytes().all(|b| (b' '..=b'~').contains(&b))
        && !text.starts_with(' ')
        && !text.ends_with(' ')
}

/// Parses a time limit such as `500ms`, `30s`, `10m` or `2h`. It must be more than zero.
pub fn parse_timeout(text: &str) -> Result<Duration, SpecError> {
    let bad = || {
        SpecError::Invalid(format!(
            "timeout '{text}' must be a number and ms, s, m or h, such as \"10m\""
        ))
    };
    let split = text.find(|c: char| !c.is_ascii_digit()).ok_or_else(bad)?;
    let (digits, unit) = text.split_at(split);
    let number: u64 = digits.parse().map_err(|_| bad())?;
    let duration = match unit {
        "ms" => Duration::from_millis(number),
        "s" => Duration::from_secs(number),
        "m" => Duration::from_secs(number.checked_mul(60).ok_or_else(bad)?),
        "h" => Duration::from_secs(number.checked_mul(3600).ok_or_else(bad)?),
        _ => return Err(bad()),
    };
    if duration.is_zero() {
        return Err(SpecError::Invalid(format!(
            "timeout '{text}' must be more than zero"
        )));
    }
    Ok(duration)
}
