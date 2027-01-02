//! HTTP/SSE LLM-serving observers implementing the methodology guards in [`poet_eval::serving`]
//! (ADR `chrysopoet/eval/llm-serving-methodology-guards`).
//!
//! Responsibilities:
//! - Inject unique random cold-prefill prefixes into OpenAI-compatible request payloads strictly
//!   *before* timing starts, and validate warm prefix anchors.
//! - Stream SSE (`text/event-stream`) or single JSON responses via [`HttpClient::send_streaming`],
//!   recording true TTFT at the first non-empty token delta, counting SSE chunks separately from
//!   token counts, and extracting authoritative `usage` / `timings` fields (or calling a real
//!   tokenizer callback — never falling back to SSE chunk counts).
//! - Launch barrier-synchronized concurrent `cN` HTTP streams, record shared-epoch `(start_ns,
//!   first_token_ns, finish_ns)` timestamps, and validate overlap and aggregate throughput via
//!   [`poet_eval::serving::verify_concurrent`].

use std::fmt;
use std::io;
use std::sync::Barrier;
use std::thread;
use std::time::{Duration, Instant};

use poet_eval::serving::{
    evaluate_stream, verify_concurrent, verify_warm_prefix, ColdPrefixGenerator, ConcurrencyPolicy,
    ConcurrentAggregate, ConcurrentStream, PrefillMode, PrefillPolicy, ServingError, StreamMetrics,
    StreamSample, StreamTiming, TokenSource, UsageStats,
};
use poet_eval::serving_gates::{
    grade_needle_suite, NeedlePrompt, NeedleSuiteConfig, NeedleSuiteVerdict, ResponseSample,
    ResponseSanityPolicy, ServingGateError,
};
use serde_json::Value as Json;

use crate::{Body, HttpClient, Method, Request};

/// Maximum buffered bytes when accumulating a non-streaming JSON response body (16 MiB).
const MAX_JSON_BODY_BYTES: usize = 16 * 1024 * 1024;

/// Maximum buffered bytes for a single unfinished SSE line (1 MiB).
const MAX_SSE_LINE_BYTES: usize = 1024 * 1024;

/// Error returned when preparing, executing, or validating an LLM HTTP/SSE observation.
#[derive(Debug)]
pub enum LlmObserveError {
    /// Transport or streaming I/O failure.
    Io(io::Error),
    /// The server returned a non-2xx HTTP status code.
    HttpStatus(u16),
    /// The request template could not be prepared (for example, missing `prompt` or `messages`).
    InvalidRequest(String),
    /// The response body was malformed JSON or exceeded safe line/body caps.
    InvalidResponse(String),
    /// The response violated an LLM-serving methodology guard.
    Serving(ServingError),
    /// The response or suite failed a serving sanity, needle, power, or triad gate.
    Gate(ServingGateError),
}

impl fmt::Display for LlmObserveError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(err) => write!(f, "LLM HTTP request failed: {err}"),
            Self::HttpStatus(code) => write!(f, "LLM server returned HTTP status {code}"),
            Self::InvalidRequest(msg) => write!(f, "invalid LLM request: {msg}"),
            Self::InvalidResponse(msg) => write!(f, "invalid LLM response: {msg}"),
            Self::Serving(err) => write!(f, "{err}"),
            Self::Gate(err) => write!(f, "{err}"),
        }
    }
}

impl std::error::Error for LlmObserveError {}

impl From<io::Error> for LlmObserveError {
    fn from(err: io::Error) -> Self {
        Self::Io(err)
    }
}

impl From<ServingError> for LlmObserveError {
    fn from(err: ServingError) -> Self {
        Self::Serving(err)
    }
}

impl From<ServingGateError> for LlmObserveError {
    fn from(err: ServingGateError) -> Self {
        Self::Gate(err)
    }
}

/// Configuration for preparing an OpenAI-compatible LLM request before timing starts.
#[derive(Debug, Clone)]
pub struct LlmRequestConfig {
    /// Target endpoint URL (for example, `http://127.0.0.1:8080/v1/chat/completions`).
    pub url: String,
    /// JSON request body (`messages` for chat completions or `prompt` for text completions).
    pub body: Json,
    /// Whether this request targets cold prefill (unique prefix) or warm prefix-cache reuse.
    pub prefill_mode: PrefillMode,
    /// Shared prefix anchor verified when `prefill_mode == PrefillMode::Warm`.
    pub warm_prefix_anchor: Option<String>,
    /// When `body["stream"] == true`, automatically inject `"stream_options": {"include_usage": true}`
    /// if absent so OpenAI-compatible servers return final usage counts.
    pub request_stream_usage: bool,
}

impl LlmRequestConfig {
    /// Creates a configuration with `request_stream_usage = true`.
    pub fn new(url: impl Into<String>, body: Json, prefill_mode: PrefillMode) -> Self {
        Self {
            url: url.into(),
            body,
            prefill_mode,
            warm_prefix_anchor: None,
            request_stream_usage: true,
        }
    }

    /// Requires `anchor` to be present in the prompt when `prefill_mode == PrefillMode::Warm`.
    pub fn with_warm_prefix_anchor(mut self, anchor: impl Into<String>) -> Self {
        self.warm_prefix_anchor = Some(anchor.into());
        self
    }
}

/// A fully serialized HTTP POST request prepared strictly *before* timing starts.
#[derive(Debug, Clone)]
pub struct PreparedLlmRequest {
    /// Serialized HTTP request ready for [`HttpClient::send_streaming`].
    pub request: Request,
    /// Prefill mode under which this payload was prepared.
    pub prefill_mode: PrefillMode,
    /// The unique cold-prefill prefix injected into this request, if `PrefillMode::Cold`.
    pub cold_prefix: Option<String>,
    /// Flattened prompt text used only if a caller supplies a real tokenizer fallback.
    pub prompt_text: String,
}

/// Prepares an LLM request payload strictly before request timing starts.
///
/// - For [`PrefillMode::Cold`], generates a unique prefix from `prefix_gen` and prepends it to
///   `prompt` or the first user message in `messages`.
/// - For [`PrefillMode::Warm`], validates any configured `warm_prefix_anchor`.
/// - When `stream: true` and `request_stream_usage` is set, ensures
///   `stream_options.include_usage = true`.
pub fn prepare_llm_request(
    config: &LlmRequestConfig,
    prefix_gen: Option<&mut ColdPrefixGenerator>,
) -> Result<PreparedLlmRequest, LlmObserveError> {
    let mut body = config.body.clone();
    let obj = body.as_object_mut().ok_or_else(|| {
        LlmObserveError::InvalidRequest("request body must be a JSON object".into())
    })?;

    let is_stream = obj.get("stream").and_then(Json::as_bool).unwrap_or(false);
    if is_stream && config.request_stream_usage {
        let stream_opts = obj
            .entry("stream_options")
            .or_insert_with(|| Json::Object(serde_json::Map::new()));
        if let Some(map) = stream_opts.as_object_mut() {
            map.entry("include_usage").or_insert(Json::Bool(true));
        }
    }

    let mut cold_prefix = None;
    let prompt_text = match config.prefill_mode {
        PrefillMode::Cold => {
            let gen = prefix_gen.ok_or_else(|| {
                LlmObserveError::InvalidRequest(
                    "ColdPrefixGenerator is required when prefill_mode is Cold".into(),
                )
            })?;
            let prefix = gen.next_prefix();
            let prompt = inject_prefix(obj, &prefix)?;
            cold_prefix = Some(prefix);
            prompt
        }
        PrefillMode::Warm => {
            let prompt = extract_prompt(obj)?;
            if let Some(anchor) = &config.warm_prefix_anchor {
                verify_warm_prefix(&prompt, anchor)?;
            }
            prompt
        }
    };

    let bytes = serde_json::to_vec(&body)
        .map_err(|err| LlmObserveError::InvalidRequest(format!("serialize JSON body: {err}")))?;
    Ok(PreparedLlmRequest {
        request: Request {
            method: Method::Post,
            url: config.url.clone(),
            body: Some(Body {
                content_type: "application/json".to_string(),
                bytes,
            }),
        },
        prefill_mode: config.prefill_mode,
        cold_prefix,
        prompt_text,
    })
}

/// Output of a single observed LLM HTTP request.
#[derive(Debug, Clone, PartialEq)]
pub struct ObservedLlmReply {
    /// Validated token, prefill, and throughput metrics.
    pub metrics: StreamMetrics,
    /// Assembled completion text observed across SSE deltas or JSON choices.
    pub completion_text: String,
    /// Unique cold-prefill prefix injected into this request, if any.
    pub cold_prefix: Option<String>,
    /// Final `finish_reason` reported by the server, when present (for example `"stop"` or `"length"`).
    pub finish_reason: Option<String>,
}

impl ObservedLlmReply {
    /// Converts this observed reply into a [`ResponseSample`] for sanity and needle grading gates.
    pub fn to_response_sample(&self) -> ResponseSample {
        ResponseSample::ok(
            self.completion_text.clone(),
            self.metrics.completion_tokens,
            self.finish_reason.clone(),
        )
    }
}

/// Incremental parser for OpenAI/llama.cpp SSE streams and single JSON completion responses.
#[derive(Debug, Default)]
pub struct SseAccumulator {
    mode: ResponseFormat,
    line_buf: Vec<u8>,
    json_buf: Vec<u8>,
    first_token_at: Option<Duration>,
    sse_chunks: u64,
    usage: Option<UsageStats>,
    completion_text: String,
    finish_reason: Option<String>,
    done: bool,
    parse_error: Option<String>,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
enum ResponseFormat {
    #[default]
    Unknown,
    Sse,
    Json,
}

impl SseAccumulator {
    /// Creates a new empty response accumulator.
    pub fn new() -> Self {
        Self::default()
    }

    /// Feeds a raw body chunk observed at `elapsed` since sending the request.
    pub fn push_chunk(&mut self, bytes: &[u8], elapsed: Duration) -> Result<(), LlmObserveError> {
        if let Some(err) = &self.parse_error {
            return Err(LlmObserveError::InvalidResponse(err.clone()));
        }
        if self.mode == ResponseFormat::Unknown {
            // Skip leading whitespace before deciding between SSE (`data:` / `:` / `event:`) and JSON (`{`).
            let combined_first = self
                .json_buf
                .iter()
                .chain(bytes.iter())
                .copied()
                .find(|b| !b.is_ascii_whitespace());
            match combined_first {
                None => {
                    self.json_buf.extend_from_slice(bytes);
                    return Ok(());
                }
                Some(b'{') => {
                    self.mode = ResponseFormat::Json;
                }
                Some(_) => {
                    self.mode = ResponseFormat::Sse;
                    let prefix = std::mem::take(&mut self.json_buf);
                    if !prefix.is_empty() {
                        self.push_sse(&prefix, elapsed)?;
                    }
                }
            }
        }
        match self.mode {
            ResponseFormat::Sse => self.push_sse(bytes, elapsed),
            ResponseFormat::Json => {
                if self.json_buf.len() + bytes.len() > MAX_JSON_BODY_BYTES {
                    return Err(LlmObserveError::InvalidResponse(format!(
                        "JSON response exceeded {} bytes",
                        MAX_JSON_BODY_BYTES
                    )));
                }
                self.json_buf.extend_from_slice(bytes);
                Ok(())
            }
            ResponseFormat::Unknown => Ok(()),
        }
    }

    fn push_sse(&mut self, bytes: &[u8], elapsed: Duration) -> Result<(), LlmObserveError> {
        for &byte in bytes {
            if byte == b'\n' {
                let line = std::mem::take(&mut self.line_buf);
                self.process_sse_line(&line, elapsed)?;
            } else {
                if self.line_buf.len() >= MAX_SSE_LINE_BYTES {
                    return Err(LlmObserveError::InvalidResponse(format!(
                        "SSE line exceeded {} bytes",
                        MAX_SSE_LINE_BYTES
                    )));
                }
                self.line_buf.push(byte);
            }
        }
        Ok(())
    }

    fn process_sse_line(&mut self, raw: &[u8], elapsed: Duration) -> Result<(), LlmObserveError> {
        let trimmed = raw.strip_suffix(b"\r").unwrap_or(raw);
        if trimmed.is_empty() || trimmed.starts_with(b":") {
            return Ok(());
        }
        let line = std::str::from_utf8(trimmed).map_err(|err| {
            LlmObserveError::InvalidResponse(format!("non-UTF-8 SSE line: {err}"))
        })?;
        let Some(payload) = line.strip_prefix("data:") else {
            return Ok(());
        };
        let payload = payload.trim();
        if payload.is_empty() {
            return Ok(());
        }
        if payload == "[DONE]" {
            self.done = true;
            return Ok(());
        }
        let event: Json = serde_json::from_str(payload).map_err(|err| {
            LlmObserveError::InvalidResponse(format!("malformed SSE JSON chunk: {err}"))
        })?;
        self.record_event(&event, elapsed, true);
        Ok(())
    }

    fn record_event(&mut self, event: &Json, elapsed: Duration, is_sse: bool) {
        let mut saw_choice = false;
        let mut saw_text = false;
        if let Some(choices) = event.get("choices").and_then(Json::as_array) {
            if !choices.is_empty() {
                saw_choice = true;
            }
            for choice in choices {
                for text in extract_choice_texts(choice) {
                    if !text.is_empty() {
                        saw_text = true;
                        self.completion_text.push_str(text);
                    }
                }
                if let Some(reason) = choice
                    .get("finish_reason")
                    .and_then(Json::as_str)
                    .filter(|s| !s.is_empty())
                {
                    self.finish_reason = Some(reason.to_string());
                }
            }
        }
        if is_sse && saw_choice {
            self.sse_chunks = self.sse_chunks.saturating_add(1);
        }
        if saw_text && self.first_token_at.is_none() {
            self.first_token_at = Some(elapsed);
        }
        if let Some(parsed) = extract_usage(event) {
            self.usage = Some(merge_usage(self.usage, parsed));
        }
    }

    /// Finalizes parsing after EOF, returning parsed usage, SSE chunk count, TTFT, and text.
    pub fn finish(mut self, total: Duration) -> Result<ParsedLlmResponse, LlmObserveError> {
        match self.mode {
            ResponseFormat::Sse => {
                if !self.line_buf.is_empty() {
                    let trailing = std::mem::take(&mut self.line_buf);
                    self.process_sse_line(&trailing, total)?;
                }
                Ok(ParsedLlmResponse {
                    usage: self.usage,
                    sse_chunks: Some(self.sse_chunks),
                    first_token_at: self.first_token_at,
                    completion_text: self.completion_text,
                    finish_reason: self.finish_reason,
                })
            }
            ResponseFormat::Json => {
                let doc: Json = serde_json::from_slice(&self.json_buf).map_err(|err| {
                    LlmObserveError::InvalidResponse(format!("malformed JSON response: {err}"))
                })?;
                self.record_event(&doc, total, false);
                Ok(ParsedLlmResponse {
                    usage: self.usage,
                    sse_chunks: None,
                    first_token_at: Some(total),
                    completion_text: self.completion_text,
                    finish_reason: self.finish_reason,
                })
            }
            ResponseFormat::Unknown => Err(LlmObserveError::InvalidResponse(
                "empty response body from LLM server".into(),
            )),
        }
    }
}

/// Raw parsed facts extracted from an SSE stream or single JSON completion response.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedLlmResponse {
    /// Server-reported usage/timings counts, when present.
    pub usage: Option<UsageStats>,
    /// Number of SSE choice chunks observed (`None` for non-streaming JSON responses).
    pub sse_chunks: Option<u64>,
    /// Elapsed time when the first non-empty token delta arrived.
    pub first_token_at: Option<Duration>,
    /// Concatenated completion text across all chunks/choices.
    pub completion_text: String,
    /// Server-reported `finish_reason`, when present.
    pub finish_reason: Option<String>,
}

/// Sends a prepared LLM request over `http`, parses streaming SSE or JSON output, resolves
/// authoritative token counts (server usage or real tokenizer — never SSE chunks), and validates
/// cold/warm prefill rules.
pub fn observe_llm_request(
    http: &dyn HttpClient,
    prepared: &PreparedLlmRequest,
    policy: &PrefillPolicy,
    limit: Duration,
    tokenizer: Option<&dyn Fn(&str) -> u64>,
) -> Result<ObservedLlmReply, LlmObserveError> {
    let mut acc = SseAccumulator::new();
    let mut parse_err: Option<LlmObserveError> = None;
    let reply = http.send_streaming(&prepared.request, limit, &mut |chunk, at| {
        if let Err(err) = acc.push_chunk(chunk, at) {
            parse_err = Some(err);
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "invalid LLM stream payload",
            ));
        }
        Ok(())
    });
    if let Some(err) = parse_err {
        return Err(err);
    }
    let reply = reply?;
    if !(200..300).contains(&reply.status) {
        return Err(LlmObserveError::HttpStatus(reply.status));
    }
    let parsed = acc.finish(reply.total)?;
    let token_source = resolve_token_source(
        parsed.usage,
        &prepared.prompt_text,
        &parsed.completion_text,
        tokenizer,
    );
    let ttft = parsed.first_token_at.unwrap_or(reply.first_byte);
    let sample = StreamSample {
        timing: StreamTiming {
            ttft_ms: ttft.as_secs_f64() * 1000.0,
            total_ms: reply.total.as_secs_f64() * 1000.0,
        },
        token_source,
        sse_chunks: parsed.sse_chunks,
        prefill_mode: prepared.prefill_mode,
    };
    let metrics = evaluate_stream(&sample, policy)?;
    Ok(ObservedLlmReply {
        metrics,
        completion_text: parsed.completion_text,
        cold_prefix: prepared.cold_prefix.clone(),
        finish_reason: parsed.finish_reason,
    })
}

/// Executes a multi-depth needle retrieval suite over `http`, injecting each [`NeedlePrompt`] into
/// a clone of `base_body` with a unique cold-prefill prefix, and grades all depths via
/// [`grade_needle_suite`].
#[allow(clippy::too_many_arguments)]
pub fn observe_needle_suite(
    http: &dyn HttpClient,
    url: &str,
    base_body: &Json,
    prompts: &[NeedlePrompt],
    needle_config: &NeedleSuiteConfig,
    prefill_policy: &PrefillPolicy,
    sanity_policy: Option<&ResponseSanityPolicy>,
    prefix_gen: &mut ColdPrefixGenerator,
    limit: Duration,
    tokenizer: Option<&dyn Fn(&str) -> u64>,
) -> Result<(NeedleSuiteVerdict, Vec<ObservedLlmReply>), LlmObserveError> {
    let mut replies = Vec::with_capacity(prompts.len());
    let mut samples = Vec::with_capacity(prompts.len());

    for needle in prompts {
        let mut body = base_body.clone();
        set_prompt_body(&mut body, &needle.prompt)?;
        let cfg = LlmRequestConfig::new(url, body, PrefillMode::Cold);
        let prepared = prepare_llm_request(&cfg, Some(prefix_gen))?;
        let reply = observe_llm_request(http, &prepared, prefill_policy, limit, tokenizer)?;
        samples.push(reply.to_response_sample());
        replies.push(reply);
    }

    let verdict = grade_needle_suite(prompts, &samples, needle_config, sanity_policy)?;
    Ok((verdict, replies))
}

fn set_prompt_body(body: &mut Json, prompt_text: &str) -> Result<(), LlmObserveError> {
    let obj = body.as_object_mut().ok_or_else(|| {
        LlmObserveError::InvalidRequest("needle base_body must be a JSON object".into())
    })?;
    if obj.contains_key("prompt") {
        obj.insert("prompt".to_string(), Json::String(prompt_text.to_string()));
        return Ok(());
    }
    if let Some(Json::Array(messages)) = obj.get_mut("messages") {
        if let Some(user_msg) = messages
            .iter_mut()
            .rev()
            .find(|m| m.get("role").and_then(Json::as_str) == Some("user"))
        {
            if let Some(map) = user_msg.as_object_mut() {
                map.insert("content".to_string(), Json::String(prompt_text.to_string()));
                return Ok(());
            }
        }
        messages.push(serde_json::json!({
            "role": "user",
            "content": prompt_text,
        }));
        return Ok(());
    }
    Err(LlmObserveError::InvalidRequest(
        "needle base_body must contain either 'prompt' or 'messages'".into(),
    ))
}

/// Executes `prepared.len()` LLM requests concurrently behind a synchronization barrier and
/// validates overlap and aggregate `cN` throughput via [`verify_concurrent`].
pub fn observe_concurrent_llm(
    http: &(dyn HttpClient + Sync),
    prepared: &[PreparedLlmRequest],
    policy: &ConcurrencyPolicy,
    limit: Duration,
    tokenizer: Option<&(dyn Fn(&str) -> u64 + Sync)>,
) -> Result<ConcurrentAggregate, LlmObserveError> {
    if prepared.len() != policy.expected_concurrency {
        return Err(LlmObserveError::Serving(
            ServingError::ConcurrencySlotCountMismatch {
                expected: policy.expected_concurrency,
                observed: prepared.len(),
            },
        ));
    }
    let barrier = Barrier::new(prepared.len());
    let epoch = Instant::now();

    let results: Vec<Result<ConcurrentStream, LlmObserveError>> = thread::scope(|scope| {
        let mut handles = Vec::with_capacity(prepared.len());
        for (slot, req) in prepared.iter().enumerate() {
            let barrier_ref = &barrier;
            handles.push(scope.spawn(move || {
                barrier_ref.wait();
                let start_offset = epoch.elapsed();
                let mut acc = SseAccumulator::new();
                let mut parse_err: Option<LlmObserveError> = None;
                let reply = http.send_streaming(&req.request, limit, &mut |chunk, at| {
                    if let Err(err) = acc.push_chunk(chunk, at) {
                        parse_err = Some(err);
                        return Err(io::Error::new(
                            io::ErrorKind::InvalidData,
                            "invalid LLM stream payload",
                        ));
                    }
                    Ok(())
                });
                if let Some(err) = parse_err {
                    return Err(err);
                }
                let reply = reply?;
                if !(200..300).contains(&reply.status) {
                    return Err(LlmObserveError::HttpStatus(reply.status));
                }
                let parsed = acc.finish(reply.total)?;
                let token_source = resolve_token_source(
                    parsed.usage,
                    &req.prompt_text,
                    &parsed.completion_text,
                    tokenizer.map(|f| f as &dyn Fn(&str) -> u64),
                );
                let start_ns = duration_to_ns(start_offset);
                let ttft_dur = parsed.first_token_at.unwrap_or(reply.first_byte);
                let first_token_ns = start_ns.saturating_add(duration_to_ns(ttft_dur).max(1));
                let finish_ns = start_ns
                    .saturating_add(duration_to_ns(reply.total).max(1))
                    .max(first_token_ns);
                Ok(ConcurrentStream {
                    slot,
                    start_ns,
                    first_token_ns,
                    finish_ns,
                    token_source,
                    sse_chunks: parsed.sse_chunks,
                    prefill_mode: req.prefill_mode,
                })
            }));
        }
        handles
            .into_iter()
            .map(|h| {
                h.join().unwrap_or_else(|_| {
                    Err(LlmObserveError::Io(io::Error::other(
                        "concurrent LLM worker thread panicked",
                    )))
                })
            })
            .collect()
    });

    let mut streams = Vec::with_capacity(results.len());
    for res in results {
        streams.push(res?);
    }
    Ok(verify_concurrent(&streams, policy)?)
}

fn resolve_token_source(
    usage: Option<UsageStats>,
    prompt_text: &str,
    completion_text: &str,
    tokenizer: Option<&dyn Fn(&str) -> u64>,
) -> Option<TokenSource> {
    if let Some(stats) = usage {
        return Some(TokenSource::ServerUsage(stats));
    }
    tokenizer.map(|count| TokenSource::Tokenizer {
        prompt_tokens: count(prompt_text),
        completion_tokens: count(completion_text),
        cached_tokens: None,
    })
}

fn duration_to_ns(d: Duration) -> u64 {
    u64::try_from(d.as_nanos()).unwrap_or(u64::MAX)
}

fn inject_prefix(
    obj: &mut serde_json::Map<String, Json>,
    prefix: &str,
) -> Result<String, LlmObserveError> {
    if let Some(Json::String(prompt)) = obj.get_mut("prompt") {
        prompt.insert_str(0, prefix);
        return Ok(prompt.clone());
    }
    if let Some(Json::Array(messages)) = obj.get_mut("messages") {
        let target_idx = messages
            .iter()
            .position(|m| m.get("role").and_then(Json::as_str) == Some("user"))
            .or_else(|| (!messages.is_empty()).then_some(0))
            .ok_or_else(|| {
                LlmObserveError::InvalidRequest("messages array must not be empty".into())
            })?;
        let content = messages[target_idx]
            .get("content")
            .and_then(Json::as_str)
            .map(|s| format!("{prefix}{s}"))
            .ok_or_else(|| {
                LlmObserveError::InvalidRequest(
                    "target message must have a string 'content' field".into(),
                )
            })?;
        if let Some(map) = messages[target_idx].as_object_mut() {
            map.insert("content".to_string(), Json::String(content));
        }
        return extract_prompt(obj);
    }
    Err(LlmObserveError::InvalidRequest(
        "request JSON must contain a string 'prompt' or a non-empty 'messages' array".into(),
    ))
}

fn extract_prompt(obj: &serde_json::Map<String, Json>) -> Result<String, LlmObserveError> {
    if let Some(prompt) = obj.get("prompt").and_then(Json::as_str) {
        return Ok(prompt.to_string());
    }
    if let Some(messages) = obj.get("messages").and_then(Json::as_array) {
        if messages.is_empty() {
            return Err(LlmObserveError::InvalidRequest(
                "messages array must not be empty".into(),
            ));
        }
        let mut combined = String::new();
        for msg in messages {
            if let Some(content) = msg.get("content").and_then(Json::as_str) {
                if !combined.is_empty() {
                    combined.push('\n');
                }
                combined.push_str(content);
            }
        }
        if !combined.is_empty() {
            return Ok(combined);
        }
    }
    Err(LlmObserveError::InvalidRequest(
        "request JSON must contain a string 'prompt' or 'messages' with string content".into(),
    ))
}

fn extract_choice_texts(choice: &Json) -> Vec<&str> {
    let mut texts = Vec::new();
    if let Some(delta) = choice.get("delta") {
        if let Some(s) = delta.get("reasoning_content").and_then(Json::as_str) {
            texts.push(s);
        }
        if let Some(s) = delta.get("reasoning").and_then(Json::as_str) {
            texts.push(s);
        }
        if let Some(s) = delta.get("content").and_then(Json::as_str) {
            texts.push(s);
        }
    }
    if let Some(message) = choice.get("message") {
        if let Some(s) = message.get("reasoning_content").and_then(Json::as_str) {
            texts.push(s);
        }
        if let Some(s) = message.get("content").and_then(Json::as_str) {
            texts.push(s);
        }
    }
    if let Some(s) = choice.get("text").and_then(Json::as_str) {
        texts.push(s);
    }
    texts
}

fn extract_usage(event: &Json) -> Option<UsageStats> {
    let timings = event.get("timings");
    let cache_from_timings = timings
        .and_then(|t| t.get("cache_n"))
        .and_then(Json::as_u64);

    if let Some(usage) = event.get("usage").filter(|u| u.is_object()) {
        let prompt_tokens = usage.get("prompt_tokens").and_then(Json::as_u64)?;
        let completion_tokens = usage.get("completion_tokens").and_then(Json::as_u64)?;
        let cached_tokens = usage
            .pointer("/prompt_tokens_details/cached_tokens")
            .and_then(Json::as_u64)
            .or_else(|| usage.get("cached_tokens").and_then(Json::as_u64))
            .or_else(|| usage.get("cache_read_input_tokens").and_then(Json::as_u64))
            .or(cache_from_timings);
        let reasoning_tokens = usage
            .pointer("/completion_tokens_details/reasoning_tokens")
            .and_then(Json::as_u64)
            .or_else(|| usage.get("reasoning_tokens").and_then(Json::as_u64));
        return Some(UsageStats {
            prompt_tokens,
            completion_tokens,
            cached_tokens,
            reasoning_tokens,
        });
    }

    if let Some(t) = timings.filter(|t| t.is_object()) {
        let prompt_n = t.get("prompt_n").and_then(Json::as_u64)?;
        let predicted_n = t.get("predicted_n").and_then(Json::as_u64)?;
        let total_prompt = prompt_n.saturating_add(cache_from_timings.unwrap_or(0));
        return Some(UsageStats {
            prompt_tokens: total_prompt,
            completion_tokens: predicted_n,
            cached_tokens: cache_from_timings,
            reasoning_tokens: None,
        });
    }
    None
}

fn merge_usage(prev: Option<UsageStats>, next: UsageStats) -> UsageStats {
    match prev {
        None => next,
        Some(old) => UsageStats {
            prompt_tokens: next.prompt_tokens,
            completion_tokens: next.completion_tokens,
            cached_tokens: next.cached_tokens.or(old.cached_tokens),
            reasoning_tokens: next.reasoning_tokens.or(old.reasoning_tokens),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::HttpReply;

    struct FakeStreamHttp {
        status: u16,
        chunks: Vec<(Vec<u8>, Duration)>,
        total: Duration,
    }

    impl HttpClient for FakeStreamHttp {
        fn send(&self, _request: &Request, _limit: Duration) -> io::Result<HttpReply> {
            Ok(HttpReply {
                status: self.status,
                first_byte: self.chunks.first().map_or(self.total, |(_, d)| *d),
                total: self.total,
            })
        }

        fn send_streaming(
            &self,
            _request: &Request,
            _limit: Duration,
            on_chunk: &mut dyn FnMut(&[u8], Duration) -> io::Result<()>,
        ) -> io::Result<HttpReply> {
            for (bytes, at) in &self.chunks {
                on_chunk(bytes, *at)?;
            }
            Ok(HttpReply {
                status: self.status,
                first_byte: self.chunks.first().map_or(self.total, |(_, d)| *d),
                total: self.total,
            })
        }
    }

    #[test]
    fn sse_parser_handles_split_tcp_chunks_and_multi_token_deltas() {
        // 3 SSE choice chunks carry 12 real tokens (4 tok/chunk under MTP/speculative decoding).
        let stream = concat!(
            "data: {\"choices\":[{\"delta\":{\"role\":\"assistant\",\"content\":\"\"}}]}\n\n",
            "data: {\"choices\":[{\"delta\":{\"content\":\"alpha beta gamma delta \"}}]}\n\n",
            "data: {\"choices\":[{\"delta\":{\"content\":\"one two three four\"}}]}\n\n",
            "data: {\"choices\":[],\"usage\":{\"prompt_tokens\":256,\"completion_tokens\":12,\"prompt_tokens_details\":{\"cached_tokens\":0}}}\n\n",
            "data: [DONE]\n\n"
        );
        // Deliberately split mid-JSON across uneven TCP reads.
        let bytes = stream.as_bytes();
        let fake = FakeStreamHttp {
            status: 200,
            chunks: vec![
                (bytes[..40].to_vec(), Duration::from_millis(50)),
                (bytes[40..150].to_vec(), Duration::from_millis(120)),
                (bytes[150..].to_vec(), Duration::from_millis(420)),
            ],
            total: Duration::from_millis(420),
        };
        let mut gen = ColdPrefixGenerator::from_seed(7);
        let cfg = LlmRequestConfig::new(
            "http://127.0.0.1:8080/v1/chat/completions",
            serde_json::json!({
                "model": "test",
                "stream": true,
                "messages": [{"role": "user", "content": "count to four"}]
            }),
            PrefillMode::Cold,
        );
        let prepared = prepare_llm_request(&cfg, Some(&mut gen)).expect("prepare cold request");
        assert!(prepared.cold_prefix.is_some());
        let body_json: Json =
            serde_json::from_slice(&prepared.request.body.as_ref().unwrap().bytes).unwrap();
        assert_eq!(
            body_json.pointer("/stream_options/include_usage"),
            Some(&Json::Bool(true))
        );

        let reply = observe_llm_request(
            &fake,
            &prepared,
            &PrefillPolicy::cold(),
            Duration::from_secs(5),
            None,
        )
        .expect("valid SSE observation");
        assert_eq!(reply.metrics.completion_tokens, 12);
        assert_eq!(reply.metrics.sse_chunks, Some(3));
        assert_eq!(reply.metrics.tokens_per_sse_chunk, Some(4.0));
        // TTFT comes from the first non-empty content delta (120 ms), NOT the empty role chunk (50 ms).
        assert!((reply.metrics.ttft_ms - 120.0).abs() < 1e-6);
    }

    #[test]
    fn missing_usage_fails_closed_without_tokenizer_and_succeeds_with_tokenizer() {
        let stream = concat!(
            "data: {\"choices\":[{\"delta\":{\"content\":\"one two three four\"}}]}\n\n",
            "data: {\"choices\":[{\"delta\":{\"content\":\" five six\"}}]}\n\n",
            "data: [DONE]\n\n"
        );
        let fake = FakeStreamHttp {
            status: 200,
            chunks: vec![(stream.as_bytes().to_vec(), Duration::from_millis(100))],
            total: Duration::from_millis(300),
        };
        let mut gen = ColdPrefixGenerator::from_seed(9);
        let cfg = LlmRequestConfig::new(
            "http://127.0.0.1:8080/v1/completions",
            serde_json::json!({"model": "test", "stream": true, "prompt": "hello world"}),
            PrefillMode::Cold,
        );
        let prepared = prepare_llm_request(&cfg, Some(&mut gen)).unwrap();

        let err = observe_llm_request(
            &fake,
            &prepared,
            &PrefillPolicy::cold(),
            Duration::from_secs(5),
            None,
        )
        .expect_err("must not substitute SSE chunks for missing usage");
        assert!(matches!(
            err,
            LlmObserveError::Serving(ServingError::MissingTokenCount { sse_chunks: 2 })
        ));

        let word_tokenizer = |text: &str| text.split_whitespace().count() as u64;
        let ok = observe_llm_request(
            &fake,
            &prepared,
            &PrefillPolicy::cold(),
            Duration::from_secs(5),
            Some(&word_tokenizer),
        )
        .expect("real tokenizer resolves token count");
        assert_eq!(ok.metrics.token_source, "tokenizer");
        assert_eq!(ok.metrics.completion_tokens, 6);
        assert_eq!(ok.metrics.sse_chunks, Some(2));
        assert_eq!(ok.metrics.tokens_per_sse_chunk, Some(3.0));
    }

    #[test]
    fn cold_prefill_rejects_llamacpp_cache_n_hit() {
        let body = serde_json::json!({
            "choices": [{"message": {"content": "ok"}}],
            "timings": {"prompt_n": 128, "predicted_n": 16, "cache_n": 1024}
        });
        let fake = FakeStreamHttp {
            status: 200,
            chunks: vec![(
                serde_json::to_vec(&body).unwrap(),
                Duration::from_millis(80),
            )],
            total: Duration::from_millis(200),
        };
        let mut gen = ColdPrefixGenerator::from_seed(11);
        let cfg = LlmRequestConfig::new(
            "http://127.0.0.1:8080/v1/chat/completions",
            serde_json::json!({
                "model": "test",
                "messages": [{"role": "user", "content": "explain kv cache"}]
            }),
            PrefillMode::Cold,
        );
        let prepared = prepare_llm_request(&cfg, Some(&mut gen)).unwrap();
        let err = observe_llm_request(
            &fake,
            &prepared,
            &PrefillPolicy::cold(),
            Duration::from_secs(5),
            None,
        )
        .expect_err("cache_n > 0 must fail cold prefill");
        assert!(matches!(
            err,
            LlmObserveError::Serving(ServingError::PrefixCacheHitInColdPrefill {
                cached_tokens: 1024,
                prompt_tokens: 1152,
                max_allowed: 0,
            })
        ));
    }
}
