//! Streamed OpenRouter Chat Completions.
//!
//! One call is one request: nothing is retried here, and there is no fallback
//! model or provider. A message is only returned once the stream has finished
//! cleanly (an accepted `finish_reason` followed by `[DONE]`), so a truncated
//! tool call can never be executed. Text passed to `on_delta` is provisional
//! until then. Dropping the future closes the connection.
//!
//! Errors are short and safe to show in the UI: they never contain the API key,
//! the request body or the configured URL.

use std::collections::{BTreeMap, HashSet, VecDeque};
use std::net::IpAddr;
use std::time::{Duration, Instant};

use anyhow::{anyhow, bail, ensure, Context, Result};
use parking_lot::Mutex;
use reqwest::header::{HeaderValue, ACCEPT, AUTHORIZATION, CONTENT_TYPE, RETRY_AFTER};
use reqwest::{redirect, Client, Response, StatusCode, Url};
use serde_json::{json, Value};

const MODEL: &str = "openai/gpt-6.3-astra";
const REASONING_EFFORT: &str = "medium";
const DEFAULT_BASE_URL: &str = "https://openrouter.ai/api/v1";

const KEY_VAR: &str = "OPENROUTER_API_KEY";
const BASE_URL_VAR: &str = "DJ_OPENROUTER_BASE_URL";
const HOURLY_VAR: &str = "DJ_AGENT_REQUESTS_PER_HOUR";
const MAX_TOKENS_VAR: &str = "DJ_AGENT_MAX_OUTPUT_TOKENS";
const TIMEOUT_VAR: &str = "DJ_AGENT_TIMEOUT_SECS";

const HOUR: Duration = Duration::from_secs(3600);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
/// Longest silence tolerated; OpenRouter sends keepalive comments while a model thinks.
const STALL_TIMEOUT: Duration = Duration::from_secs(90);

/// Raw stream limit. Every token costs a few hundred bytes of JSON framing.
const MAX_STREAM_BYTES: usize = 64 << 20;
const MAX_EVENT_BYTES: usize = 4 << 20;
/// Limit on the text and tool arguments that are kept.
const MAX_MESSAGE_BYTES: usize = 4 << 20;
const MAX_ERROR_BODY_BYTES: usize = 16 << 10;
const MAX_ERROR_CHARS: usize = 300;
const MAX_TOOL_CALLS: u64 = 64;

/// The model finished cleanly without saying or doing anything.
#[derive(Debug)]
pub struct Empty;

impl std::fmt::Display for Empty {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str("the AI returned an empty response")
    }
}

impl std::error::Error for Empty {}

static LIMITER: Limiter = Limiter::new();

/// Whether an API key is set. Other settings are checked by [`complete`], which
/// says what is wrong with them.
pub fn configured() -> bool {
    env(KEY_VAR).is_some()
}

/// Sends one request and returns the finished assistant message:
/// `{"role":"assistant","content":string|null,"tool_calls"?:[..]}`. `content` is
/// null only when there are tool calls; each call's `arguments` is a string
/// holding a complete JSON object.
pub async fn complete(
    messages: Vec<Value>,
    tools: &[Value],
    on_delta: impl FnMut(&str) + Send,
) -> Result<Value> {
    let config = Config::from_lookup(env)?;
    complete_with(&config, &LIMITER, messages, tools, on_delta).await
}

fn env(name: &str) -> Option<String> {
    std::env::var(name).ok().map(|v| v.trim().to_owned()).filter(|v| !v.is_empty())
}

/// Deliberately not `Debug`: it holds the key.
struct Config {
    url: Url,
    key: String,
    loopback: bool,
    requests_per_hour: usize,
    max_tokens: u64,
    timeout: Duration,
    stall_timeout: Duration,
}

impl Config {
    fn from_lookup(get: impl Fn(&str) -> Option<String>) -> Result<Self> {
        let number = |name: &str, default: u64, min: u64, max: u64| -> Result<u64> {
            let Some(raw) = get(name) else { return Ok(default) };
            raw.parse()
                .ok()
                .filter(|n| (min..=max).contains(n))
                .ok_or_else(|| anyhow!("{name} must be a whole number from {min} to {max}"))
        };
        let key = get(KEY_VAR).with_context(|| format!("{KEY_VAR} is not set"))?;
        let (url, loopback) = endpoint(&get(BASE_URL_VAR).unwrap_or_else(|| DEFAULT_BASE_URL.into()))?;
        Ok(Self {
            url,
            key,
            loopback,
            // 0 blocks every request.
            requests_per_hour: number(HOURLY_VAR, 80, 0, 10_000)? as usize,
            // Includes reasoning tokens, so it has to be well above the size of a timeline.
            max_tokens: number(MAX_TOKENS_VAR, 6_000, 1_000, 128_000)?,
            timeout: Duration::from_secs(number(TIMEOUT_VAR, 300, 5, 1_800)?),
            stall_timeout: STALL_TIMEOUT,
        })
    }
}

/// The chat completions URL, and whether it is on this machine.
fn endpoint(base: &str) -> Result<(Url, bool)> {
    // The value is never echoed: it could carry credentials.
    let url = Url::parse(&format!("{}/chat/completions", base.trim_end_matches('/')))
        .map_err(|_| anyhow!("{BASE_URL_VAR} is not a valid URL"))?;
    ensure!(
        url.username().is_empty() && url.password().is_none() && url.query().is_none() && url.fragment().is_none(),
        "{BASE_URL_VAR} must not contain credentials, a query or a fragment"
    );
    let host = url.host_str().unwrap_or_default();
    let loopback = host.eq_ignore_ascii_case("localhost")
        || host.trim_matches(['[', ']']).parse::<IpAddr>().is_ok_and(|ip| ip.is_loopback());
    ensure!(
        url.scheme() == "https" || (url.scheme() == "http" && loopback),
        "{BASE_URL_VAR} must use https (plain http is only allowed for localhost)"
    );
    Ok((url, loopback))
}

/// Sliding one-hour window over the requests started by this process.
struct Limiter(Mutex<VecDeque<Instant>>);

impl Limiter {
    const fn new() -> Self {
        Self(Mutex::new(VecDeque::new()))
    }

    /// Failed and cancelled requests count too: they may still be billed.
    fn reserve(&self, limit: usize, now: Instant) -> Result<()> {
        let mut started = self.0.lock();
        while started.front().is_some_and(|t| now.saturating_duration_since(*t) >= HOUR) {
            started.pop_front();
        }
        if started.len() >= limit {
            // With a lowered limit, several entries have to expire first.
            let wait = started
                .get(started.len() - limit)
                .map(|t| HOUR.saturating_sub(now.saturating_duration_since(*t)).as_secs().div_ceil(60));
            match wait {
                Some(minutes) => bail!(
                    "AI request limit reached ({limit} per hour, {HOURLY_VAR}); next request possible in about {minutes} min"
                ),
                None => bail!("AI requests are disabled ({HOURLY_VAR}=0)"),
            }
        }
        started.push_back(now);
        Ok(())
    }
}

async fn complete_with(
    config: &Config,
    limiter: &Limiter,
    messages: Vec<Value>,
    tools: &[Value],
    on_delta: impl FnMut(&str) + Send,
) -> Result<Value> {
    let sequence = tools.iter().any(|t| t["function"]["name"] == "submit_sequence");
    let max_tokens = config.max_tokens * if sequence { 2 } else { 1 };
    send(config, limiter, request_body(max_tokens, messages, tools), on_delta).await
}

pub async fn moderate(messages: Vec<Value>) -> Result<Value> {
    radio_completion(messages, &LIMITER, 8192).await
}

// Guest conversations cannot exhaust the conductor's hourly planning allowance.
pub async fn listen(messages: Vec<Value>) -> Result<Value> {
    static CHAT: Limiter = Limiter::new();
    radio_completion(messages, &CHAT, 1200).await
}

async fn radio_completion(messages: Vec<Value>, limiter: &Limiter, tokens:u64) -> Result<Value> {
    let config = Config::from_lookup(env)?;
    let body = json!({
        "model":"deepseek/deepseek-v4.1-flash-1214",
        "provider":{"sort":"throughput","quantizations":["fp16","bf16","fp32","unknown"]},
        "messages":messages, "stream":true, "max_tokens":config.max_tokens.min(tokens),
        "response_format":{"type":"json_object"}, "reasoning":{"enabled":false}
    });
    let reply = send(&config, limiter, body, |_| {}).await?;
    Ok(serde_json::from_str(reply["content"].as_str().context("missing radio plan")?)?)
}

async fn send(config: &Config, limiter: &Limiter, body: Value, on_delta: impl FnMut(&str) + Send) -> Result<Value> {
    let mut auth = HeaderValue::from_str(&format!("Bearer {}", config.key))
        .map_err(|_| anyhow!("{KEY_VAR} contains invalid characters"))?;
    auth.set_sensitive(true);
    let body = serde_json::to_vec(&body)?;

    // Redirects are refused so that the key and the audio only go to the configured host.
    let mut client = Client::builder().connect_timeout(CONNECT_TIMEOUT).redirect(redirect::Policy::none());
    if config.loopback {
        client = client.no_proxy();
    }
    let client = client.build().map_err(|_| anyhow!("could not set up the HTTPS client"))?;

    limiter.reserve(config.requests_per_hour, Instant::now())?;
    let request = client
        .post(config.url.clone())
        .header(AUTHORIZATION, auth)
        .header(CONTENT_TYPE, "application/json")
        .header(ACCEPT, "text/event-stream")
        .body(body);

    tokio::time::timeout(config.timeout, async {
        let response = stall(config, request.send()).await?;
        if response.status() != StatusCode::OK {
            return Err(http_error(config, response).await);
        }
        let is_sse = response
            .headers()
            .get(CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .is_some_and(|v| v.trim_start().to_ascii_lowercase().starts_with("text/event-stream"));
        if !is_sse {
            let detail = error_detail(config, response).await;
            bail!("OpenRouter did not return a stream{detail}");
        }
        read_stream(config, response, on_delta).await
    })
    .await
    .map_err(|_| anyhow!("the AI response took longer than {} s ({TIMEOUT_VAR})", config.timeout.as_secs()))?
}

fn request_body(max_tokens: u64, messages: Vec<Value>, tools: &[Value]) -> Value {
    let mut body = json!({
        "model": MODEL,
        "messages": messages,
        "stream": true,
        "max_tokens": max_tokens,
        "reasoning": { "effort": REASONING_EFFORT },
        "provider": { "allow_fallbacks": false, "require_parameters": true },
    });
    if !tools.is_empty() {
        body["tools"] = json!(tools);
        body["tool_choice"] = json!("auto");
    }
    body
}

/// Awaits one network step, with a limit on silence and a safe error message.
async fn stall<T>(config: &Config, step: impl std::future::Future<Output = reqwest::Result<T>>) -> Result<T> {
    match tokio::time::timeout(config.stall_timeout, step).await {
        Ok(Ok(value)) => Ok(value),
        // reqwest errors can contain the URL, so only the kind is reported.
        Ok(Err(e)) if e.is_connect() => bail!("could not connect to OpenRouter"),
        Ok(Err(_)) => bail!("the connection to OpenRouter failed"),
        Err(_) => bail!("OpenRouter sent nothing for {} s", config.stall_timeout.as_secs()),
    }
}

async fn read_stream(config: &Config, mut response: Response, mut on_delta: impl FnMut(&str) + Send) -> Result<Value> {
    let mut sse = SseParser::default();
    let mut message = Message::default();
    let mut received = 0;
    while let Some(chunk) = stall(config, response.chunk()).await? {
        received += chunk.len();
        ensure!(received <= MAX_STREAM_BYTES, "the AI response was too large");
        for &byte in chunk.iter() {
            let Some(data) = sse.push(byte)? else { continue };
            if data == b"[DONE]" {
                return message.finish();
            }
            let event: Value =
                serde_json::from_slice(&data).map_err(|_| anyhow!("OpenRouter sent a malformed stream event"))?;
            message.apply(&event, &config.key, &mut on_delta)?;
        }
    }
    bail!("the AI response was cut off before it finished")
}

async fn http_error(config: &Config, response: Response) -> anyhow::Error {
    let status = response.status();
    let retry = response
        .headers()
        .get(RETRY_AFTER)
        .and_then(|v| v.to_str().ok()?.trim().parse::<u32>().ok())
        .map(|s| format!(", retry in {s} s"))
        .unwrap_or_default();
    let summary = match status.as_u16() {
        401 => format!("OpenRouter rejected the API key; check {KEY_VAR}"),
        402 => "the OpenRouter account or key is out of credits".into(),
        429 => "OpenRouter is rate limiting requests".into(),
        300..=399 => format!("OpenRouter answered with an unexpected redirect; check {BASE_URL_VAR}"),
        500..=599 => "OpenRouter or the model provider is unavailable".into(),
        _ => "OpenRouter refused the request".into(),
    };
    let detail = error_detail(config, response).await;
    anyhow!("{summary} (HTTP {}{retry}){detail}", status.as_u16())
}

/// `": <message>"` from an error body, or nothing if there is no usable one.
async fn error_detail(config: &Config, mut response: Response) -> String {
    let mut body = Vec::new();
    while let Ok(Some(chunk)) = stall(config, response.chunk()).await {
        let room = MAX_ERROR_BODY_BYTES - body.len();
        body.extend_from_slice(&chunk[..chunk.len().min(room)]);
        if body.len() == MAX_ERROR_BODY_BYTES {
            break;
        }
    }
    serde_json::from_slice::<Value>(&body)
        .ok()
        .and_then(|v| Some(format!(": {}", clean(v["error"]["message"].as_str()?, &config.key))))
        .unwrap_or_default()
}

/// Makes remote text safe to show: no keys, one line, bounded length.
fn clean(text: &str, key: &str) -> String {
    // Very short (dummy) keys would mangle ordinary words.
    let text = if key.len() >= 8 { text.replace(key, "[redacted]") } else { text.to_owned() };
    let words: Vec<&str> = text
        .split(|c: char| c.is_whitespace() || c.is_control())
        .filter(|w| !w.is_empty())
        .map(|w| if w.contains("sk-") { "[redacted]" } else { w })
        .collect();
    let line = words.join(" ");
    match line.char_indices().nth(MAX_ERROR_CHARS) {
        Some((end, _)) => format!("{}…", &line[..end]),
        None => line,
    }
}

/// Incremental server-sent events parser that yields the `data` of each event.
/// It works on bytes because chunks can split lines and UTF-8 sequences.
#[derive(Default)]
struct SseParser {
    line: Vec<u8>,
    data: Vec<u8>,
    has_data: bool,
    after_cr: bool,
}

impl SseParser {
    fn push(&mut self, byte: u8) -> Result<Option<Vec<u8>>> {
        let after_cr = std::mem::replace(&mut self.after_cr, byte == b'\r');
        match byte {
            b'\n' if after_cr => Ok(None),
            b'\n' | b'\r' => Ok(self.end_line()),
            _ => {
                ensure!(
                    self.line.len() + self.data.len() < MAX_EVENT_BYTES,
                    "OpenRouter sent an oversized stream event"
                );
                self.line.push(byte);
                Ok(None)
            }
        }
    }

    fn end_line(&mut self) -> Option<Vec<u8>> {
        if self.line.is_empty() {
            return std::mem::take(&mut self.has_data).then(|| std::mem::take(&mut self.data));
        }
        // Comments (keepalives) and other fields are ignored.
        if let Some(value) = self.line.strip_prefix(b"data:") {
            if self.has_data {
                self.data.push(b'\n');
            }
            self.data.extend_from_slice(value.strip_prefix(b" ").unwrap_or(value));
            self.has_data = true;
        }
        self.line.clear();
        None
    }
}

#[derive(Default)]
struct ToolCall {
    id: String,
    name: String,
    arguments: String,
}

/// The assistant message while it is being streamed.
#[derive(Default)]
struct Message {
    public_summary: String,
    content: String,
    refusal: String,
    tool_calls: BTreeMap<u64, ToolCall>,
    finished: bool,
    size: usize,
}

impl Message {
    fn apply(&mut self, event: &Value, key: &str, on_delta: &mut impl FnMut(&str)) -> Result<()> {
        let choice = &event["choices"][0];
        if let Some(error) = [&event["error"], &choice["error"]].into_iter().find(|e| !e.is_null()) {
            let detail = error["message"].as_str().unwrap_or("no details given");
            bail!("the model provider failed while answering: {}", clean(detail, key));
        }
        if let Some(usage) = event["usage"].as_object() {
            let tokens = |name| usage.get(name).and_then(Value::as_u64);
            tracing::debug!(prompt = tokens("prompt_tokens"), completion = tokens("completion_tokens"), "AI token usage");
        }

        let delta = &choice["delta"];
        // Only explicitly public summary fragments. Never collect reasoning text or encrypted details.
        for part in delta["reasoning_details"].as_array().into_iter().flatten() {
            if part["type"] == "reasoning.summary" {
                if let Some(text) = part["summary"].as_str() {
                    let room = 1200usize.saturating_sub(self.public_summary.chars().count());
                    self.public_summary.extend(text.chars().take(room));
                }
            }
        }
        if let Some(text) = delta["content"].as_str().filter(|t| !t.is_empty()) {
            self.grow(text)?;
            self.content.push_str(text);
            on_delta(text);
        }
        if let Some(text) = delta["refusal"].as_str() {
            self.grow(text)?;
            self.refusal.push_str(text);
        }
        for part in delta["tool_calls"].as_array().into_iter().flatten() {
            self.apply_tool_call(part)?;
        }

        match choice["finish_reason"].as_str() {
            None => {}
            Some("stop" | "tool_calls") => self.finished = true,
            Some("length") => bail!("the AI response hit the output token limit ({MAX_TOKENS_VAR})"),
            Some("content_filter") => bail!("the AI response was blocked by a content filter"),
            Some(other) => bail!("the AI response ended unexpectedly: {}", clean(other, key)),
        }
        Ok(())
    }

    /// The first fragment of a call has its id and name, later ones only more
    /// arguments. Parallel calls are told apart by index.
    fn apply_tool_call(&mut self, part: &Value) -> Result<()> {
        let index = part["index"]
            .as_u64()
            .filter(|i| *i < MAX_TOOL_CALLS)
            .context("the AI sent a tool call with an invalid index")?;
        let function = &part["function"];
        let arguments = function["arguments"].as_str().unwrap_or_default();
        self.grow(arguments)?;
        let call = self.tool_calls.entry(index).or_default();
        for (field, value) in [(&mut call.id, &part["id"]), (&mut call.name, &function["name"])] {
            if let Some(value) = value.as_str().filter(|_| field.is_empty()) {
                field.push_str(value);
            }
        }
        call.arguments.push_str(arguments);
        Ok(())
    }

    fn grow(&mut self, text: &str) -> Result<()> {
        self.size += text.len();
        ensure!(self.size <= MAX_MESSAGE_BYTES, "the AI response was too large");
        Ok(())
    }

    /// Called on `[DONE]`.
    fn finish(self) -> Result<Value> {
        ensure!(self.finished, "the AI response was cut off before it finished");
        ensure!(self.refusal.is_empty(), "the AI declined to answer");
        let mut ids = HashSet::new();
        let mut calls = Vec::with_capacity(self.tool_calls.len());
        for call in self.tool_calls.into_values() {
            ensure!(
                !call.id.is_empty() && !call.name.is_empty() && ids.insert(call.id.clone()),
                "the AI sent an incomplete tool call"
            );
            // Tools without parameters may stream no arguments at all.
            let arguments = if call.arguments.trim().is_empty() { "{}".into() } else { call.arguments };
            ensure!(
                serde_json::from_str::<Value>(&arguments).is_ok_and(|v| v.is_object()),
                "the AI sent a tool call with invalid arguments"
            );
            calls.push(json!({
                "id": call.id,
                "type": "function",
                "function": { "name": call.name, "arguments": arguments },
            }));
        }
        if calls.is_empty() {
            ensure!(!self.content.trim().is_empty(), Empty);
        }
        let content = if self.content.is_empty() { Value::Null } else { Value::String(self.content) };
        let mut reply = json!({ "role": "assistant", "content": content });
        if !calls.is_empty() {
            reply["tool_calls"] = Value::Array(calls);
        }
        if !self.public_summary.is_empty() {
            reply["_public_summary"] = Value::String(self.public_summary);
        }
        Ok(reply)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::{TcpListener, TcpStream};

    const KEY: &str = "sk-or-v1-supersecretvalue";
    const SSE_HEAD: &str = "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\nconnection: close\r\n\r\n";
    const DONE: &str = "data: [DONE]\n\n";

    #[test]
    fn only_explicit_public_summaries_survive_the_stream() {
        let mut message = Message::default();
        for part in ["A sync", "opated kick"] {
            message.apply(&json!({"choices":[{"delta":{
                "content":"ok", "reasoning":"private", "reasoning_details":[
                    {"type":"reasoning.text","text":"private"},
                    {"type":"reasoning.encrypted","data":"private"},
                    {"type":"reasoning.summary","summary":part}
                ]
            },"finish_reason":"stop"}]}), KEY, &mut |_| {}).unwrap();
        }
        let reply = message.finish().unwrap();
        assert_eq!(reply["_public_summary"], "A syncopated kick");
        assert!(!reply.to_string().contains("private"));
    }

    fn lookup<'a>(vars: &'a [(&'a str, &'a str)]) -> impl Fn(&str) -> Option<String> + 'a {
        move |name| vars.iter().find(|(k, _)| *k == name).map(|(_, v)| v.to_string())
    }

    async fn server() -> (TcpListener, Config) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}/api/v1", listener.local_addr().unwrap());
        let config = Config::from_lookup(lookup(&[(KEY_VAR, KEY), (BASE_URL_VAR, &base)])).unwrap();
        (listener, config)
    }

    /// Accepts one connection and returns it with the request head and JSON body.
    async fn accept(listener: &TcpListener) -> (TcpStream, String, Value) {
        let (mut socket, _) = listener.accept().await.unwrap();
        let mut raw = Vec::new();
        loop {
            let mut buf = [0; 4096];
            let n = socket.read(&mut buf).await.unwrap();
            assert!(n > 0, "request ended early");
            raw.extend_from_slice(&buf[..n]);
            let Some(end) = raw.windows(4).position(|w| w == b"\r\n\r\n") else { continue };
            let head = String::from_utf8(raw[..end].to_vec()).unwrap().to_lowercase();
            let length: usize =
                head.lines().find_map(|l| l.strip_prefix("content-length: ")).unwrap().parse().unwrap();
            if raw.len() >= end + 4 + length {
                return (socket, head, serde_json::from_slice(&raw[end + 4..]).unwrap());
            }
        }
    }

    /// Runs one request against a server that answers with `pieces`, then closes.
    async fn exchange(pieces: &[&[u8]], tools: &[Value]) -> (Result<Value>, String, String, Value) {
        let (listener, config) = server().await;
        let mut streamed = String::new();
        let limiter = Limiter::new();
        let client =
            complete_with(&config, &limiter, vec![json!({"role":"user","content":"hi"})], tools, |d| streamed.push_str(d));
        let serve = async {
            let (mut socket, head, body) = accept(&listener).await;
            for piece in pieces {
                // The client may already have given up on a bad response.
                let _ = socket.write_all(piece).await;
                let _ = socket.flush().await;
                tokio::time::sleep(Duration::from_millis(2)).await;
            }
            (head, body)
        };
        let (result, (head, body)) = tokio::join!(client, serve);
        (result, streamed, head, body)
    }

    async fn stream(events: &str) -> Result<Value> {
        exchange(&[SSE_HEAD.as_bytes(), events.as_bytes()], &[]).await.0
    }

    fn event(delta: Value, finish: Option<&str>) -> String {
        format!("data: {}\n\n", json!({"choices":[{"index":0,"delta":delta,"finish_reason":finish}]}))
    }

    fn tool_delta(index: u64, id: Option<&str>, name: Option<&str>, arguments: &str) -> Value {
        json!({"tool_calls":[{"index":index,"id":id,"function":{"name":name,"arguments":arguments}}]})
    }

    #[tokio::test]
    async fn streams_text_and_sends_the_expected_request() {
        let events = format!(
            ": OPENROUTER PROCESSING\r\n\r\n{}{}data: {}\n\n{DONE}",
            event(json!({"role":"assistant","content":"Drop "}), None),
            event(json!({"content":"ü🎧"}), Some("stop")),
            json!({"choices":[],"usage":{"prompt_tokens":3,"completion_tokens":2}}),
        );
        // One byte at a time, so lines and UTF-8 sequences are split everywhere.
        let mut pieces = vec![SSE_HEAD.as_bytes()];
        pieces.extend(events.as_bytes().chunks(1));
        let tools = [json!({"type":"function","function":{"name":"play"}})];
        let (result, streamed, head, body) = exchange(&pieces, &tools).await;

        assert_eq!(result.unwrap(), json!({"role":"assistant","content":"Drop ü🎧"}));
        assert_eq!(streamed, "Drop ü🎧");
        assert!(head.starts_with("post /api/v1/chat/completions "), "{head}");
        assert!(head.contains(&format!("authorization: bearer {KEY}")));
        assert_eq!(
            body,
            json!({
                "model": "openai/gpt-6.3-astra",
                "messages": [{"role":"user","content":"hi"}],
                "stream": true,
                "max_tokens": 6_000,
                "reasoning": {"effort":"medium"},
                "provider": {"allow_fallbacks":false,"require_parameters":true},
                "tools": tools,
                "tool_choice": "auto",
            })
        );
    }

    #[tokio::test]
    async fn assembles_interleaved_tool_calls() {
        let events = [
            event(tool_delta(0, Some("a"), Some("load"), ""), None),
            event(tool_delta(1, Some("b"), Some("status"), ""), None),
            event(tool_delta(0, None, None, "{\"deck\":"), None),
            event(tool_delta(0, None, None, "\"A\"}"), None),
            event(json!({}), Some("tool_calls")),
            DONE.into(),
        ]
        .concat();
        assert_eq!(
            stream(&events).await.unwrap(),
            json!({"role":"assistant","content":null,"tool_calls":[
                {"id":"a","type":"function","function":{"name":"load","arguments":"{\"deck\":\"A\"}"}},
                {"id":"b","type":"function","function":{"name":"status","arguments":"{}"}},
            ]})
        );
    }

    #[tokio::test]
    async fn rejects_everything_but_completed_responses() {
        let text = event(json!({"content":"partial"}), None);
        let stop = event(json!({}), Some("stop"));
        let call = |args| event(tool_delta(0, Some("a"), Some("load"), args), Some("tool_calls"));
        let cases = [
            (text.clone(), "cut off"),
            (format!("{text}{stop}"), "cut off"),
            (format!("{text}{DONE}"), "cut off"),
            (format!("{text}{}{DONE}", event(json!({}), Some("length"))), "token limit"),
            (format!("{text}{}{DONE}", event(json!({}), Some("content_filter"))), "content filter"),
            (format!("{text}{}{DONE}", event(json!({}), Some("error"))), "ended unexpectedly"),
            (format!("{stop}{DONE}"), "empty response"),
            (format!("{}{stop}{DONE}", event(json!({"refusal":"no"}), None)), "declined"),
            (format!("{}{DONE}", call("{\"deck\":")), "invalid arguments"),
            (format!("{}{DONE}", call("[1]")), "invalid arguments"),
            (format!("{}{stop}{DONE}", event(tool_delta(0, None, Some("load"), "{}"), None)), "incomplete tool call"),
            (event(tool_delta(MAX_TOOL_CALLS, Some("a"), Some("load"), "{}"), None), "invalid index"),
            ("data: {oops\n\n".into(), "malformed"),
            (
                format!("{text}data: {}\n\n", json!({"error":{"code":502,"message":format!("lost {KEY}")},
                    "choices":[{"delta":{"content":""},"finish_reason":"error"}]})),
                "failed while answering: lost [redacted]",
            ),
        ];
        for (events, expected) in cases {
            let error = stream(&events).await.unwrap_err().to_string();
            assert!(error.contains(expected), "{events}: {error}");
        }
    }

    #[tokio::test]
    async fn reports_http_errors_without_secrets() {
        let message = format!("bad {KEY}\nline {}", "x".repeat(MAX_ERROR_BODY_BYTES / 2));
        let body = json!({"error":{"code":429,"message":message}}).to_string();
        let response = format!(
            "HTTP/1.1 429 Too Many Requests\r\nretry-after: 7\r\nconnection: close\r\ncontent-length: {}\r\n\r\n{body}",
            body.len()
        );
        let error = format!("{:?}", exchange(&[response.as_bytes()], &[]).await.0.unwrap_err());
        assert!(error.contains("rate limiting requests (HTTP 429, retry in 7 s): bad [redacted] line xxx"), "{error}");
        assert!(!error.contains("supersecret") && error.len() < 600, "{error}");

        // Redirects are not followed, and a 200 that is not a stream is an error.
        let redirect = "HTTP/1.1 307 Moved\r\nlocation: http://127.0.0.1:1/\r\ncontent-length: 0\r\n\r\n";
        let error = exchange(&[redirect.as_bytes()], &[]).await.0.unwrap_err().to_string();
        assert!(error.contains("unexpected redirect"), "{error}");
        let json = "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: 2\r\n\r\n{}";
        let error = exchange(&[json.as_bytes()], &[]).await.0.unwrap_err().to_string();
        assert!(error.contains("did not return a stream"), "{error}");
    }

    #[tokio::test]
    async fn connection_errors_do_not_reveal_the_url() {
        let (listener, config) = server().await;
        drop(listener);
        let error = complete_with(&config, &Limiter::new(), vec![], &[], |_| {}).await.unwrap_err();
        assert_eq!(format!("{error:?}").lines().next(), Some("could not connect to OpenRouter"));
        assert!(!format!("{error:?}").contains("127.0.0.1"));
    }

    #[tokio::test]
    async fn times_out_on_silence_and_on_endless_keepalives() {
        let (listener, mut config) = server().await;
        config.stall_timeout = Duration::from_millis(100);
        let limiter = Limiter::new();
        let silent = async {
            let held = accept(&listener).await;
            std::future::pending::<()>().await;
            drop(held);
        };
        tokio::select! {
            result = complete_with(&config, &limiter, vec![], &[], |_| {}) => {
                assert!(result.unwrap_err().to_string().contains("sent nothing"));
            }
            _ = silent => unreachable!(),
        }

        config.stall_timeout = Duration::from_secs(10);
        config.timeout = Duration::from_millis(200);
        let chatty = async {
            let (mut socket, ..) = accept(&listener).await;
            socket.write_all(SSE_HEAD.as_bytes()).await.unwrap();
            loop {
                let _ = socket.write_all(b": OPENROUTER PROCESSING\n\n").await;
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        };
        tokio::select! {
            result = complete_with(&config, &limiter, vec![], &[], |_| {}) => {
                assert!(result.unwrap_err().to_string().contains("took longer"));
            }
            _ = chatty => unreachable!(),
        }
    }

    #[tokio::test]
    async fn dropping_the_future_closes_the_connection() {
        let (listener, config) = server().await;
        let (started_tx, mut started) = tokio::sync::mpsc::unbounded_channel();
        let request = tokio::spawn(async move {
            complete_with(&config, &Limiter::new(), vec![], &[], move |_| started_tx.send(()).unwrap()).await
        });
        let (mut socket, ..) = accept(&listener).await;
        socket.write_all(SSE_HEAD.as_bytes()).await.unwrap();
        socket.write_all(event(json!({"content":"go"}), None).as_bytes()).await.unwrap();
        started.recv().await.unwrap();
        request.abort();

        let closed = tokio::time::timeout(Duration::from_secs(5), socket.read(&mut [0; 16])).await;
        assert!(matches!(closed, Ok(Ok(0) | Err(_))), "{closed:?}");
    }

    #[tokio::test]
    async fn the_limit_stops_requests_before_they_are_sent() {
        let (_listener, mut config) = server().await;
        config.requests_per_hour = 0;
        let error = complete_with(&config, &Limiter::new(), vec![], &[], |_| {}).await.unwrap_err();
        assert!(error.to_string().contains("disabled"), "{error}");
    }

    #[test]
    fn limiter_uses_a_sliding_hour() {
        let limiter = Limiter::new();
        let start = Instant::now();
        let at = |minutes: u64| start + Duration::from_secs(minutes * 60);
        limiter.reserve(2, at(0)).unwrap();
        limiter.reserve(2, at(30)).unwrap();
        let error = limiter.reserve(2, at(40)).unwrap_err().to_string();
        assert!(error.contains("2 per hour") && error.contains("about 20 min"), "{error}");
        // After lowering the limit to 1, the newer request has to expire as well.
        assert!(limiter.reserve(1, at(40)).unwrap_err().to_string().contains("about 50 min"));
        limiter.reserve(2, at(60)).unwrap();
        assert!(limiter.reserve(2, at(61)).is_err());
    }

    #[test]
    fn validates_settings() {
        let load = |vars: &[(&str, &str)]| Config::from_lookup(lookup(vars)).map_err(|e| e.to_string());
        assert!(load(&[]).err().unwrap().contains(KEY_VAR));

        let config = load(&[(KEY_VAR, KEY)]).ok().unwrap();
        assert_eq!(config.url.as_str(), "https://openrouter.ai/api/v1/chat/completions");
        assert_eq!((config.requests_per_hour, config.max_tokens, config.timeout.as_secs()), (80, 6_000, 300));
        for (name, value) in [(HOURLY_VAR, "-1"), (HOURLY_VAR, "lots"), (MAX_TOKENS_VAR, "5"), (TIMEOUT_VAR, "0")] {
            assert!(load(&[(KEY_VAR, KEY), (name, value)]).err().unwrap().contains(name));
        }

        for base in ["http://localhost:9/v1/", "http://127.0.0.1:9", "http://[::1]:9", "https://example.com/v1"] {
            assert!(endpoint(base).is_ok(), "{base}");
        }
        for base in ["http://example.com", "http://127.0.0.1.example.com", "ftp://localhost", "nope",
            "https://user:hunter2@example.com", "https://example.com/?key=hunter2"]
        {
            let error = endpoint(base).err().unwrap().to_string();
            assert!(!error.contains("hunter2") && error.contains(BASE_URL_VAR), "{base}: {error}");
        }
    }

    #[test]
    fn sse_parser_handles_line_endings_fields_and_limits() {
        let mut sse = SseParser::default();
        let mut events = Vec::new();
        for byte in *b": hi\r\n\r\nevent: x\r\ndata: a\r\ndata:b\r\n\r\ndata: c\r\rid: 1\n\ndata: d\n\n" {
            events.extend(sse.push(byte).unwrap());
        }
        assert_eq!(events, [b"a\nb".to_vec(), b"c".to_vec(), b"d".to_vec()]);
        assert!((0..=MAX_EVENT_BYTES).any(|_| sse.push(b'x').is_err()));
    }

    #[test]
    fn the_future_is_send() {
        fn check(_: impl Send) {}
        check(complete(vec![], &[], |_| {}));
    }
}
