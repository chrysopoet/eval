//! Numeric model-step observations. No requests, responses or tool content.
use std::collections::BTreeSet;

include!("../../../shared/error_codes.rs");

/// Why an observation cannot be used.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    /// A time precedes an earlier event.
    Clock,
    /// A counter is inconsistent or overflows.
    Count,
    /// Step identity is repeated or outside the declared attempt.
    Identity,
    /// Independent totals disagree with measured steps.
    Mismatch,
}

error_codes! {
    Error;
    Error::Clock => "clock", Error::Clock;
    Error::Count => "count", Error::Count;
    Error::Identity => "identity", Error::Identity;
    Error::Mismatch => "mismatch", Error::Mismatch;
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.code())
    }
}

impl std::error::Error for Error {}

/// What the provider counts as prompt tokens.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Basis {
    /// All input tokens, including prefix hits.
    Supplied,
    /// Only tokens processed in this step.
    Evaluated,
}

/// Token counters. Missing values are never filled from attempt totals.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Tokens {
    /// Total prompt length.
    pub supplied: Option<u64>,
    /// Prefix already in cache.
    pub reused: Option<u64>,
    /// Freshly processed prompt.
    pub evaluated: Option<u64>,
    /// All generated tokens, including reasoning.
    pub generated: Option<u64>,
    /// Reasoning tokens when separately reported.
    pub reasoning: Option<u64>,
}

fn add(left: Option<u64>, right: Option<u64>) -> Result<Option<u64>, Error> {
    left.zip(right)
        .map(|(a, b)| a.checked_add(b).ok_or(Error::Count))
        .transpose()
}

impl Tokens {
    /// Normalize one provider observation with explicitly declared semantics.
    pub fn new(
        basis: Basis,
        prompt: Option<u64>,
        reused: Option<u64>,
        generated: Option<u64>,
        reasoning: Option<u64>,
    ) -> Result<Self, Error> {
        let (supplied, evaluated) = match basis {
            Basis::Supplied => {
                let fresh = prompt
                    .zip(reused)
                    .map(|(all, hit)| all.checked_sub(hit).ok_or(Error::Count))
                    .transpose()?;
                (prompt, fresh)
            }
            Basis::Evaluated => (add(prompt, reused)?, prompt),
        };
        let tokens = Self {
            supplied,
            reused,
            evaluated,
            generated,
            reasoning,
        };
        tokens.validate()?;
        Ok(tokens)
    }

    fn validate(self) -> Result<(), Error> {
        if self
            .reasoning
            .zip(self.generated)
            .is_some_and(|(r, g)| r > g)
            || self.reused.zip(self.supplied).is_some_and(|(r, s)| r > s)
            || self
                .evaluated
                .zip(self.supplied)
                .is_some_and(|(e, s)| e > s)
            || add(self.reused, self.evaluated)?
                .zip(self.supplied)
                .is_some_and(|(n, s)| n != s)
        {
            return Err(Error::Count);
        }
        Ok(())
    }

    fn plus(self, other: Self) -> Result<Self, Error> {
        Ok(Self {
            supplied: add(self.supplied, other.supplied)?,
            reused: add(self.reused, other.reused)?,
            evaluated: add(self.evaluated, other.evaluated)?,
            generated: add(self.generated, other.generated)?,
            reasoning: add(self.reasoning, other.reasoning)?,
        })
    }

    fn fields(self) -> [Option<u64>; 5] {
        [
            self.supplied,
            self.reused,
            self.evaluated,
            self.generated,
            self.reasoning,
        ]
    }
}

/// Terminal stream status, independent of the attempt's grade.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Status {
    /// Normal end, possibly with no output.
    Finished,
    /// Cancelled after zero or more chunks.
    Cancelled,
    /// Transport or provider failed.
    Failed,
}

/// One inference step, even when it requested no tools.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Step {
    /// Zero-based ordinal within the attempt.
    pub id: usize,
    /// First nonempty reasoning, text or tool fragment after request start.
    pub first_output: Option<u64>,
    /// End minus start in the caller's monotonic clock units.
    pub elapsed: u64,
    /// Provider counts available at termination.
    pub tokens: Tokens,
    /// Explicit stream end.
    pub status: Status,
}

/// Observer for a single request. Metadata and empty fragments are not output.
pub struct Stream {
    id: usize,
    start: u64,
    last: u64,
    first: Option<u64>,
}

impl Stream {
    /// Start before sending the request.
    pub fn new(id: usize, start: u64) -> Self {
        Self {
            id,
            start,
            last: start,
            first: None,
        }
    }

    /// Supply only the combined byte length of content fragments in a chunk.
    pub fn chunk(&mut self, now: u64, bytes: usize) -> Result<(), Error> {
        if now < self.last {
            return Err(Error::Clock);
        }
        self.last = now;
        if bytes != 0 {
            self.first.get_or_insert(now - self.start);
        }
        Ok(())
    }

    /// Close once, retaining observations on failure.
    pub fn finish(mut self, end: u64, status: Status, tokens: Tokens) -> Result<Step, Error> {
        self.chunk(end, 0)?;
        tokens.validate()?;
        Ok(Step {
            id: self.id,
            first_output: self.first,
            elapsed: end - self.start,
            tokens,
            status,
        })
    }
}

/// Reconciliation of one attempt, independent of tool counts.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Audit {
    /// Number of expected steps with no record.
    pub missing: usize,
    /// First absent ordinal, even when later records exist.
    pub first_missing: Option<usize>,
    /// Sums known for every step. Gaps invalidate all sums.
    pub totals: Tokens,
    /// Steps after initial prefill with a positive prompt and zero reuse.
    /// Unknown if any eligible step lacks the required counters.
    pub full_rereads: Option<usize>,
    /// Number of failed or cancelled streams retained.
    pub interrupted: usize,
}

/// Compare numeric steps to independent attempt totals. Repeated links
/// from tools are allowed. A link to an absent model step is invalid.
pub fn reconcile(
    expected: usize,
    steps: &[Step],
    tool_parents: &[usize],
    reported: Tokens,
) -> Result<Audit, Error> {
    reported.validate()?;
    let mut ids = BTreeSet::new();
    let mut totals: Option<Tokens> = None;
    let mut rereads = Some(0);
    let mut interrupted = 0;
    let mut minimum = [0u64; 5];
    for step in steps {
        if step.id >= expected || !ids.insert(step.id) {
            return Err(Error::Identity);
        }
        if step.first_output.is_some_and(|t| t > step.elapsed) {
            return Err(Error::Clock);
        }
        step.tokens.validate()?;
        for (sum, value) in minimum.iter_mut().zip(step.tokens.fields()) {
            *sum = sum
                .checked_add(value.unwrap_or_default())
                .ok_or(Error::Count)?;
        }
        totals = Some(match totals {
            Some(sum) => sum.plus(step.tokens)?,
            None => step.tokens,
        });
        interrupted += usize::from(step.status != Status::Finished);
        if step.id != 0 {
            rereads = match (rereads, step.tokens.supplied, step.tokens.reused) {
                (Some(n), Some(0), _) => Some(n),
                (Some(n), Some(_), Some(hits)) => Some(n + usize::from(hits == 0)),
                _ => None,
            };
        }
    }
    if tool_parents.iter().any(|id| !ids.contains(id)) {
        return Err(Error::Identity);
    }
    let missing = expected - ids.len();
    let first_missing = (0..expected).find(|id| !ids.contains(id));
    let totals = totals.unwrap_or_else(|| {
        if expected == 0 {
            Tokens {
                supplied: Some(0),
                reused: Some(0),
                evaluated: Some(0),
                generated: Some(0),
                reasoning: Some(0),
            }
        } else {
            Tokens::default()
        }
    });
    for ((sum, total), min) in totals
        .fields()
        .into_iter()
        .zip(reported.fields())
        .zip(minimum)
    {
        if let Some(total) = total {
            if min > total || (missing == 0 && sum.is_some_and(|n| n != total)) {
                return Err(Error::Mismatch);
            }
        }
    }
    let complete = missing == 0;
    Ok(Audit {
        missing,
        first_missing,
        totals: if complete { totals } else { Tokens::default() },
        full_rereads: if complete { rereads } else { None },
        interrupted,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stable_error_codes() {
        let mut codes = BTreeSet::new();
        for (error, code) in examples() {
            assert_eq!(error.code(), code);
            assert!(codes.insert(code));
        }
        assert_eq!(codes.len(), CODES.len());
    }

    #[test]
    fn reconcile_zero_expected_steps_treats_totals_as_zero_and_detects_mismatches() {
        let zero_totals = Tokens {
            supplied: Some(0),
            reused: Some(0),
            evaluated: Some(0),
            generated: Some(0),
            reasoning: Some(0),
        };
        let ok_default = reconcile(0, &[], &[], Tokens::default()).unwrap();
        assert_eq!(ok_default.missing, 0);
        assert_eq!(ok_default.totals, zero_totals);
        let ok_zero = reconcile(0, &[], &[], zero_totals).unwrap();
        assert_eq!(ok_zero.totals, zero_totals);
        let nonzero = Tokens {
            supplied: Some(10),
            ..Tokens::default()
        };
        assert_eq!(reconcile(0, &[], &[], nonzero), Err(Error::Mismatch));
        let nonzero_gen = Tokens {
            generated: Some(1),
            ..Tokens::default()
        };
        assert_eq!(reconcile(0, &[], &[], nonzero_gen), Err(Error::Mismatch));
    }
}
