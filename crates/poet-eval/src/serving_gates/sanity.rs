use super::{detect_shingle_loop, ServingGateError, ShingleLoopPolicy, ShingleLoopReport};

/// Policy guarding individual LLM responses against transport errors, truncation, empty outputs,
/// and repeated-shingle loops.
#[derive(Debug, Clone, PartialEq)]
pub struct ResponseSanityPolicy {
    /// Reject empty or whitespace-only completions (default `true`).
    pub require_non_empty: bool,
    /// Minimum completion tokens required (default `1`).
    pub min_completion_tokens: u64,
    /// `finish_reason` values treated as invalid/truncated (defaults to `["length", "error", "content_filter"]`).
    pub reject_finish_reasons: Vec<String>,
    /// When `true`, reject responses that omit `finish_reason` altogether (default `false`).
    pub require_finish_reason: bool,
    /// Optional repeated-shingle loop detector applied to `completion_text` (defaults to enabled).
    pub shingle_policy: Option<ShingleLoopPolicy>,
}

impl Default for ResponseSanityPolicy {
    fn default() -> Self {
        Self {
            require_non_empty: true,
            min_completion_tokens: 1,
            reject_finish_reasons: vec![
                "length".to_string(),
                "error".to_string(),
                "content_filter".to_string(),
            ],
            require_finish_reason: false,
            shingle_policy: Some(ShingleLoopPolicy::default()),
        }
    }
}

impl ResponseSanityPolicy {
    /// Creates a policy tailored for fixed-token throughput runs where `"length"` termination is
    /// expected, while still rejecting errors, empty replies, and shingle loops.
    pub fn fixed_length_benchmark() -> Self {
        Self {
            reject_finish_reasons: vec!["error".to_string(), "content_filter".to_string()],
            ..Self::default()
        }
    }

    /// Requires the server to explicitly report a non-rejected `finish_reason` (e.g. `"stop"`).
    pub fn with_require_finish_reason(mut self, require: bool) -> Self {
        self.require_finish_reason = require;
        self
    }

    /// Overrides the shingle loop policy (`None` disables loop detection).
    pub fn with_shingle_policy(mut self, shingle_policy: Option<ShingleLoopPolicy>) -> Self {
        self.shingle_policy = shingle_policy;
        self
    }
}

/// Summary of a single LLM response passed to [`check_response_sanity`] or
/// [`super::grade_needle_response`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResponseSample {
    /// HTTP status code returned by the server (200..300 considered healthy).
    pub http_status: u16,
    /// Optional transport-level failure detail (causes immediate rejection).
    pub transport_error: Option<String>,
    /// Final completion text produced by the model.
    pub completion_text: String,
    /// Authoritative completion token count (from server usage or tokenizer).
    pub completion_tokens: u64,
    /// Optional `finish_reason` reported by the server (e.g. `"stop"`, `"length"`).
    pub finish_reason: Option<String>,
}

impl ResponseSample {
    /// Constructs a healthy HTTP 200 response sample.
    pub fn ok(
        completion_text: impl Into<String>,
        completion_tokens: u64,
        finish_reason: Option<String>,
    ) -> Self {
        Self {
            http_status: 200,
            transport_error: None,
            completion_text: completion_text.into(),
            completion_tokens,
            finish_reason,
        }
    }
}

/// Validates a single LLM response against transport, status, completeness, truncation, and
/// shingle-loop sanity checks.
pub fn check_response_sanity(
    sample: &ResponseSample,
    policy: &ResponseSanityPolicy,
) -> Result<Option<ShingleLoopReport>, ServingGateError> {
    if let Some(err) = &sample.transport_error {
        return Err(ServingGateError::RequestFailed {
            detail: err.clone(),
        });
    }
    if !(200..300).contains(&sample.http_status) {
        return Err(ServingGateError::RequestFailed {
            detail: format!("HTTP status {}", sample.http_status),
        });
    }
    if policy.require_non_empty && sample.completion_text.trim().is_empty() {
        return Err(ServingGateError::EmptyResponse);
    }
    if sample.completion_tokens < policy.min_completion_tokens {
        return Err(ServingGateError::TooFewCompletionTokens {
            observed: sample.completion_tokens,
            minimum: policy.min_completion_tokens,
        });
    }
    match &sample.finish_reason {
        Some(reason) => {
            let lowered = reason.trim().to_ascii_lowercase();
            if policy
                .reject_finish_reasons
                .iter()
                .any(|r| r.to_ascii_lowercase() == lowered)
            {
                return Err(ServingGateError::TruncatedResponse {
                    finish_reason: reason.clone(),
                });
            }
        }
        None if policy.require_finish_reason => {
            return Err(ServingGateError::MissingFinishReason);
        }
        None => {}
    }
    if let Some(shingle_policy) = &policy.shingle_policy {
        let report = detect_shingle_loop(&sample.completion_text, shingle_policy)?;
        return Ok(Some(report));
    }
    Ok(None)
}
