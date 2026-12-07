//! Local BigBear Capability Gateway discovery, model catalog import, and streaming `llm.chat` client.
//!
//! Always connects to loopback `127.0.0.1` with system proxies bypassed and no `Origin` header,
//! matching `docs/dev/guides/20261018-GUIDE-外部EXE免Key调用文本模型.md`.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use bgx_prompt_optimize::{OptimizeError, TextReply};
use bgx_text_http::{LlmContentPart, TextTransportContent, TextTransportMessage};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::error_ui;

pub const DEFAULT_GATEWAY_PORT: u16 = 18500;
const PROBE_CONNECT_TIMEOUT_MS: u64 = 450;
const PROBE_TOTAL_TIMEOUT_MS: u64 = 1500;
const POLL_INTERVAL_MS: u64 = 250;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct BigBearModelDto {
    pub id: String,
    pub binding_id: String,
    pub provider: String,
    pub display_name: String,
    pub account_name: Option<String>,
    pub supports_vision: bool,
    pub is_default: bool,
    #[serde(default)]
    pub thinking: Option<BigBearThinkingCapability>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct BigBearThinkingCapability {
    pub supported: bool,
    #[serde(default)]
    pub default_enabled: Option<bool>,
    #[serde(default)]
    pub effort: Option<BigBearThinkingEffort>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct BigBearThinkingEffort {
    pub levels: Vec<String>,
    #[serde(default)]
    pub default_level: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct BigBearProbeResult {
    pub connected: bool,
    pub available: bool,
    pub base_url: String,
    pub supports_stream: bool,
    pub models: Vec<BigBearModelDto>,
    pub default_model_id: Option<String>,
    pub default_binding_id: Option<String>,
    pub reason: Option<String>,
}

impl BigBearProbeResult {
    fn offline(base_url: String, reason: impl Into<String>) -> Self {
        Self {
            connected: false,
            available: false,
            base_url,
            supports_stream: false,
            models: Vec::new(),
            default_model_id: None,
            default_binding_id: None,
            reason: Some(reason.into()),
        }
    }

    pub fn resolve_selection(
        &self,
        preferred_binding: Option<&str>,
        preferred_model: Option<&str>,
    ) -> Option<&BigBearModelDto> {
        let bid = preferred_binding.map(str::trim).filter(|s| !s.is_empty());
        let mid = preferred_model.map(str::trim).filter(|s| !s.is_empty());
        if let (Some(b), Some(m)) = (bid, mid) {
            if let Some(found) = self
                .models
                .iter()
                .find(|row| row.binding_id == b && row.id == m)
            {
                return Some(found);
            }
        }
        if let Some(m) = mid {
            if let Some(found) = self.models.iter().find(|row| row.id == m) {
                return Some(found);
            }
        }
        self.models
            .iter()
            .find(|row| row.is_default)
            .or_else(|| self.models.first())
    }
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq, Default)]
#[serde(rename_all = "camelCase")]
pub struct StreamEvent {
    pub kind: String,
    pub text: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub request_chars: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub received_chars: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub round: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub round_limit: Option<u8>,
}

impl StreamEvent {
    pub fn reset_submitting(request_chars: u64) -> Self {
        Self {
            kind: "reset".into(),
            status: Some("submitting".into()),
            request_chars: Some(request_chars),
            ..Self::default()
        }
    }

    pub fn stage(status: impl Into<String>) -> Self {
        Self {
            kind: "status".into(),
            status: Some(status.into()),
            ..Self::default()
        }
    }

    pub fn stage_with_request(status: impl Into<String>, request_chars: u64) -> Self {
        Self {
            kind: "status".into(),
            status: Some(status.into()),
            request_chars: Some(request_chars),
            ..Self::default()
        }
    }

    pub fn delta_text(text: String, received_chars: u64) -> Self {
        Self {
            kind: "delta".into(),
            text,
            status: Some("receiving".into()),
            received_chars: Some(received_chars),
            ..Self::default()
        }
    }

    pub fn round_marker(round: u8, limit: u8) -> Self {
        Self {
            kind: "status".into(),
            status: Some("submitting".into()),
            round: Some(round),
            round_limit: Some(limit),
            ..Self::default()
        }
    }
}

pub type StreamCallback = Arc<dyn Fn(StreamEvent) + Send + Sync>;

pub fn resolve_gateway_base_url(override_url: Option<&str>) -> String {
    if let Some(url) = override_url.map(str::trim).filter(|s| !s.is_empty()) {
        return url.trim_end_matches('/').to_string();
    }
    if let Ok(url) = std::env::var("BGX_BIGBEAR_GATEWAY_URL") {
        let trimmed = url.trim().trim_end_matches('/');
        if !trimmed.is_empty() {
            return trimmed.to_string();
        }
    }
    let port = read_registry_port().unwrap_or(DEFAULT_GATEWAY_PORT);
    format!("http://127.0.0.1:{port}")
}

fn read_registry_port() -> Option<u16> {
    let base = std::env::var("LOCALAPPDATA").ok()?;
    let path = PathBuf::from(base)
        .join("BigBear")
        .join("capability-gateway")
        .join("registry.json");
    let raw = std::fs::read_to_string(path).ok()?;
    let value: Value = serde_json::from_str(&raw).ok()?;
    value
        .get("port")
        .and_then(Value::as_u64)
        .and_then(|p| u16::try_from(p).ok())
        .filter(|&p| p > 0)
}

fn loopback_client(connect_timeout: Duration, request_timeout: Option<Duration>) -> Result<reqwest::Client, OptimizeError> {
    let mut builder = reqwest::Client::builder()
        .no_proxy()
        .http1_only()
        .connect_timeout(connect_timeout);
    if let Some(timeout) = request_timeout {
        builder = builder.timeout(timeout);
    }
    builder.build().map_err(|err| {
        error_ui::err("BIGBEAR_HTTP_CLIENT", format!("无法创建比格熊本地客户端：{err}"))
    })
}

fn run_async<T>(fut: impl std::future::Future<Output = T>) -> Result<T, OptimizeError> {
    if tokio::runtime::Handle::try_current().is_ok() {
        Ok(tokio::task::block_in_place(|| {
            tokio::runtime::Handle::current().block_on(fut)
        }))
    } else {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|err| error_ui::err("BIGBEAR_RUNTIME", format!("无法启动本地探测运行时：{err}")))?;
        Ok(rt.block_on(fut))
    }
}

pub fn probe_gateway(override_url: Option<&str>) -> BigBearProbeResult {
    let base_url = resolve_gateway_base_url(override_url);
    match run_async(probe_gateway_async(base_url.clone())) {
        Ok(result) => result,
        Err(err) => BigBearProbeResult::offline(base_url, err.message),
    }
}

pub async fn probe_gateway_async(base_url: String) -> BigBearProbeResult {
    let Ok(client) = loopback_client(
        Duration::from_millis(PROBE_CONNECT_TIMEOUT_MS),
        Some(Duration::from_millis(PROBE_TOTAL_TIMEOUT_MS)),
    ) else {
        return BigBearProbeResult::offline(base_url, "无法初始化本地探测客户端");
    };

    let health_url = format!("{base_url}/v1/health");
    let health_resp = match client.get(&health_url).send().await {
        Ok(resp) => resp,
        Err(_) => {
            return BigBearProbeResult::offline(base_url, "未检测到运行中的比格熊服务");
        }
    };
    if !health_resp.status().is_success() {
        return BigBearProbeResult::offline(base_url, "比格熊能力网关未就绪");
    }
    let Ok(health_json) = health_resp.json::<Value>().await else {
        return BigBearProbeResult::offline(base_url, "比格熊健康检查返回异常");
    };
    if health_json.get("identity").and_then(Value::as_str) != Some("capability-gateway")
        || health_json.get("status").and_then(Value::as_str) != Some("ok")
    {
        return BigBearProbeResult::offline(base_url, "端口响应不是比格熊能力网关");
    }

    let models_url = format!("{base_url}/v1/catalog/models?capability=llm.chat");
    let models_resp = match client.get(&models_url).send().await {
        Ok(resp) => resp,
        Err(_) => {
            return BigBearProbeResult {
                connected: true,
                available: false,
                base_url,
                supports_stream: false,
                models: Vec::new(),
                default_model_id: None,
                default_binding_id: None,
                reason: Some("无法读取比格熊文本模型列表".into()),
            };
        }
    };
    if !models_resp.status().is_success() {
        return BigBearProbeResult {
            connected: true,
            available: false,
            base_url,
            supports_stream: false,
            models: Vec::new(),
            default_model_id: None,
            default_binding_id: None,
            reason: Some("读取比格熊文本模型目录失败".into()),
        };
    }
    let Ok(models_json) = models_resp.json::<Value>().await else {
        return BigBearProbeResult {
            connected: true,
            available: false,
            base_url,
            supports_stream: false,
            models: Vec::new(),
            default_model_id: None,
            default_binding_id: None,
            reason: Some("比格熊文本模型目录格式无效".into()),
        };
    };

    let supports_stream = models_json
        .get("supportsStream")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let mut models = Vec::new();
    if let Some(arr) = models_json.get("models").and_then(Value::as_array) {
        for item in arr {
            let Some(id) = item
                .get("id")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
            else {
                continue;
            };
            let binding_id = item
                .get("bindingId")
                .and_then(Value::as_str)
                .map(str::trim)
                .unwrap_or("")
                .to_string();
            let provider = item
                .get("provider")
                .and_then(Value::as_str)
                .unwrap_or("text_openai_compat")
                .to_string();
            let display_name = item
                .get("displayName")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .unwrap_or_else(|| fallback_display_name(id));
            let account_name = item
                .get("accountName")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            let supports_vision = item
                .get("supportsVision")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let is_default = item
                .get("isDefault")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let thinking = item.get("thinking").and_then(|v| {
                serde_json::from_value::<BigBearThinkingCapability>(v.clone()).ok()
            });
            models.push(BigBearModelDto {
                id: id.to_string(),
                binding_id,
                provider,
                display_name,
                account_name,
                supports_vision,
                is_default,
                thinking,
            });
        }
    }
    models.sort_by(|a, b| b.is_default.cmp(&a.is_default));
    let default_row = models.iter().find(|m| m.is_default).or_else(|| models.first());
    let default_model_id = default_row.map(|m| m.id.clone());
    let default_binding_id = default_row
        .map(|m| m.binding_id.clone())
        .filter(|s| !s.is_empty());
    let available = !models.is_empty();
    let reason = if available {
        None
    } else {
        Some("比格熊已运行，但尚未配置可用的文本模型".into())
    };
    BigBearProbeResult {
        connected: true,
        available,
        base_url,
        supports_stream,
        models,
        default_model_id,
        default_binding_id,
        reason,
    }
}

/// Extract a readable label when an older BigBear returns raw `adapter:<plugin>:sdk-v2.<b64>` ids.
fn fallback_display_name(model_id: &str) -> String {
    if let Some(pos) = model_id.find("sdk-v2.") {
        let encoded = &model_id[pos + "sdk-v2.".len()..];
        if let Some(decoded) = decode_base64url(encoded) {
            if let Ok(v) = serde_json::from_slice::<Value>(&decoded) {
                if let Some(inner) = v
                    .get("modelId")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    return inner.to_string();
                }
            }
        }
    }
    model_id.to_string()
}

fn decode_base64url(input: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(input.len() * 3 / 4);
    let mut buf: u32 = 0;
    let mut bits: u8 = 0;
    for b in input.bytes() {
        let val = match b {
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'-' | b'+' => 62,
            b'_' | b'/' => 63,
            b'=' => break,
            _ => return None,
        };
        buf = (buf << 6) | u32::from(val);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push(((buf >> bits) & 0xff) as u8);
        }
    }
    Some(out)
}

pub struct BigBearChatRequest<'a> {
    pub base_url: &'a str,
    pub binding_id: Option<&'a str>,
    pub model_id: Option<&'a str>,
    pub messages: &'a [TextTransportMessage],
    pub json_mode: bool,
    pub output_schema: Option<&'a Value>,
    pub max_output_tokens: Option<u32>,
    pub enable_thinking: Option<bool>,
    pub thinking_effort: Option<&'a str>,
    pub supports_stream: bool,
    pub timeout_secs: Option<u64>,
    pub check_cancel: fn() -> Result<(), OptimizeError>,
    pub on_stream: Option<&'a StreamCallback>,
}

pub fn complete_via_bigbear(req: BigBearChatRequest<'_>) -> Result<TextReply, OptimizeError> {
    (req.check_cancel)()?;
    if req
        .messages
        .iter()
        .any(|m| m.content.video_count() > 0 || m.content.image_count() > 0)
    {
        return Err(error_ui::err(
            "BIGBEAR_MULTIMODAL_UNSUPPORTED",
            "比格熊本地文本对话接口暂不支持直接附带图片或视频附件，请移除媒体附件或切回独立设置。",
        ));
    }
    let chat_messages: Vec<Value> = req
        .messages
        .iter()
        .map(|m| {
            json!({
                "role": m.role,
                "content": flatten_transport_text(&m.content),
            })
        })
        .collect();

    let mut params = serde_json::Map::new();
    params.insert("messages".into(), Value::Array(chat_messages.clone()));
    if let Some(bid) = req.binding_id.map(str::trim).filter(|s| !s.is_empty()) {
        params.insert("bindingId".into(), json!(bid));
    }
    if let Some(mid) = req.model_id.map(str::trim).filter(|s| !s.is_empty()) {
        params.insert("modelId".into(), json!(mid));
    }
    if req.json_mode || req.output_schema.is_some() {
        params.insert("jsonMode".into(), json!(true));
    }
    if let Some(schema) = req.output_schema {
        params.insert("schema".into(), schema.clone());
    }
    if let Some(max_tokens) = req.max_output_tokens.filter(|&v| v > 0) {
        params.insert("maxOutputTokens".into(), json!(max_tokens));
    }
    if let Some(enabled) = req.enable_thinking {
        params.insert("enableThinking".into(), json!(enabled));
    }
    if let Some(effort) = req
        .thinking_effort
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        params.insert("thinkingEffort".into(), json!(effort));
    }
    let full_params = Value::Object(params);
    let minimal_params = json!({ "messages": chat_messages });

    let request_chars = chat_messages
        .iter()
        .map(|message| {
            message
                .get("content")
                .and_then(Value::as_str)
                .map(|content| content.chars().count() as u64)
                .unwrap_or(0)
        })
        .sum();
    if let Some(cb) = req.on_stream {
        cb(StreamEvent::reset_submitting(request_chars));
        cb(StreamEvent::stage_with_request("waiting_body", request_chars));
    }

    let timeout = req.timeout_secs.filter(|&s| s > 0).map(Duration::from_secs);
    let base_url = req.base_url.trim_end_matches('/').to_string();
    let check_cancel = req.check_cancel;
    let on_stream = req.on_stream.cloned();
    let try_stream = req.supports_stream;

    run_async(async move {
        let fut = async {
            if try_stream {
                match complete_sse_async(
                    &base_url,
                    &full_params,
                    check_cancel,
                    on_stream.as_ref(),
                )
                .await
                {
                    Ok(reply) => return Ok(reply),
                    Err(StreamAttemptError::FallbackToJobs) => {}
                    Err(StreamAttemptError::Fatal(err)) => return Err(err),
                }
            }
            complete_jobs_async(
                &base_url,
                &full_params,
                &minimal_params,
                check_cancel,
                on_stream.as_ref(),
            )
            .await
        };
        if let Some(limit) = timeout {
            match tokio::time::timeout(limit, fut).await {
                Ok(res) => res,
                Err(_) => Err(error_ui::timeout()),
            }
        } else {
            fut.await
        }
    })?
}

enum StreamAttemptError {
    FallbackToJobs,
    Fatal(OptimizeError),
}

async fn complete_sse_async(
    base_url: &str,
    params: &Value,
    check_cancel: fn() -> Result<(), OptimizeError>,
    on_stream: Option<&StreamCallback>,
) -> Result<TextReply, StreamAttemptError> {
    let client = loopback_client(Duration::from_secs(10), None)
        .map_err(StreamAttemptError::Fatal)?;
    let url = format!("{base_url}/v1/llm/chat/stream");
    let send_fut = client
        .post(&url)
        .header("Content-Type", "application/json")
        .header("Accept", "text/event-stream")
        .json(params)
        .send();

    let mut resp = await_cancellable(send_fut, check_cancel)
        .await
        .map_err(StreamAttemptError::Fatal)?
        .map_err(|err| {
            StreamAttemptError::Fatal(error_ui::err(
                "BIGBEAR_DISCONNECTED",
                format!("无法连接比格熊本地服务，请确认比格熊仍在运行：{err}"),
            ))
        })?;

    let status = resp.status();
    if status.as_u16() == 404 || status.as_u16() == 405 {
        return Err(StreamAttemptError::FallbackToJobs);
    }
    if !status.is_success() {
        let body = resp.text().await.unwrap_or_default();
        return Err(StreamAttemptError::Fatal(parse_gateway_http_error(
            status.as_u16(),
            &body,
        )));
    }

    let mut pending = Vec::<u8>::new();
    let mut current_event = String::new();
    let mut data_lines = Vec::<String>::new();
    let mut accumulated = String::new();
    let mut preview = StreamPreviewExtractor::new();
    let mut received_chars = 0u64;
    let mut final_reply: Option<TextReply> = None;

    loop {
        let next_chunk = await_cancellable(resp.chunk(), check_cancel)
            .await
            .map_err(StreamAttemptError::Fatal)?
            .map_err(|err| {
                StreamAttemptError::Fatal(error_ui::err(
                    "BIGBEAR_STREAM_READ",
                    format!("读取比格熊流式响应中断：{err}"),
                ))
            })?;
        let Some(chunk) = next_chunk else {
            break;
        };
        pending.extend_from_slice(&chunk);
        while let Some(pos) = pending.iter().position(|&b| b == b'\n') {
            let mut line_bytes: Vec<u8> = pending.drain(..=pos).collect();
            while matches!(line_bytes.last(), Some(b'\n' | b'\r')) {
                line_bytes.pop();
            }
            let line = String::from_utf8_lossy(&line_bytes);
            if line.is_empty() {
                if !data_lines.is_empty() {
                    let data_str = data_lines.join("\n");
                    let ev = if current_event.is_empty() {
                        "message"
                    } else {
                        current_event.as_str()
                    };
                    if let Some(reply) = handle_sse_event(ev, &data_str, &mut accumulated, &mut preview, &mut received_chars, on_stream,
                    )
                    .map_err(StreamAttemptError::Fatal)?
                    {
                        final_reply = Some(reply);
                    }
                    current_event.clear();
                    data_lines.clear();
                }
                continue;
            }
            if line.starts_with(':') {
                continue;
            }
            if let Some(ev) = line.strip_prefix("event:") {
                current_event = ev.trim().to_string();
            } else if let Some(d) = line.strip_prefix("data:") {
                data_lines.push(d.trim_start().to_string());
            }
        }
    }

    if !data_lines.is_empty() && final_reply.is_none() {
        let data_str = data_lines.join("\n");
        let ev = if current_event.is_empty() {
            "message"
        } else {
            current_event.as_str()
        };
        if let Some(reply) =
            handle_sse_event(ev, &data_str, &mut accumulated, &mut preview, &mut received_chars, on_stream)
                .map_err(StreamAttemptError::Fatal)?
        {
            final_reply = Some(reply);
        }
    }

    if let Some(reply) = final_reply {
        return Ok(reply);
    }
    if !accumulated.is_empty() {
        return Ok(TextReply {
            content: accumulated,
            finish_reason: None,
            raw_json: None,
        });
    }
    Err(StreamAttemptError::Fatal(error_ui::err(
        "BIGBEAR_STREAM_EMPTY",
        "比格熊流式响应提前结束且未返回内容。",
    )))
}

fn handle_sse_event(
    event: &str,
    data: &str,
    accumulated: &mut String,
    preview: &mut StreamPreviewExtractor,
    received_chars: &mut u64,
    on_stream: Option<&StreamCallback>,
) -> Result<Option<TextReply>, OptimizeError> {
    let parsed: Value = serde_json::from_str(data).unwrap_or(Value::Null);
    match event {
        "status" => {
            if let Some(cb) = on_stream {
                let kind = parsed
                    .get("kind")
                    .and_then(Value::as_str)
                    .unwrap_or("waiting_body")
                    .to_string();
                let mapped = match kind.as_str() {
                    "connecting" | "working" | "queued" | "running" | "generating" => {
                        "waiting_body".to_string()
                    }
                    other => other.to_string(),
                };
                cb(StreamEvent::stage(mapped));
            }
            Ok(None)
        }
        "delta" => {
            if let Some(piece) = parsed.get("text").and_then(Value::as_str) {
                if !piece.is_empty() {
                    accumulated.push_str(piece);
                    if let Some(display_piece) = preview.push(piece) {
                        *received_chars = received_chars.saturating_add(
                            display_piece.chars().count() as u64,
                        );
                        if let Some(cb) = on_stream {
                            cb(StreamEvent::delta_text(display_piece, *received_chars));
                        }
                    }
                }
            }
            Ok(None)
        }
        "done" => {
            let content = parsed
                .pointer("/message/content")
                .and_then(Value::as_str)
                .map(str::to_string)
                .unwrap_or_else(|| accumulated.clone());
            let finish_reason = parsed
                .get("finishReason")
                .and_then(Value::as_str)
                .map(str::to_string);
            Ok(Some(TextReply {
                content,
                finish_reason,
                raw_json: Some(parsed),
            }))
        }
        "error" => {
            let code = parsed
                .get("code")
                .and_then(Value::as_str)
                .unwrap_or("BIGBEAR_EXEC");
            let msg = parsed
                .get("userSpeech")
                .and_then(Value::as_str)
                .or_else(|| parsed.get("message").and_then(Value::as_str))
                .unwrap_or("比格熊模型调用失败");
            Err(error_ui::err(code, msg))
        }
        _ => Ok(None),
    }
}

async fn complete_jobs_async(
    base_url: &str,
    full_params: &Value,
    minimal_params: &Value,
    check_cancel: fn() -> Result<(), OptimizeError>,
    on_stream: Option<&StreamCallback>,
) -> Result<TextReply, OptimizeError> {
    let client = loopback_client(Duration::from_secs(10), Some(Duration::from_secs(30)))?;
    let submit_url = format!("{base_url}/v1/jobs");
    let mut use_params = full_params.clone();
    let mut retried_minimal = false;

    let job_id = loop {
        (check_cancel)()?;
        let idempotency_key = format!(
            "po-{}-{}",
            std::process::id(),
            Instant::now().elapsed().as_nanos()
        );
        let body = json!({
            "capability": "llm.chat",
            "params": use_params,
            "idempotencyKey": idempotency_key,
        });
        let resp = await_cancellable(client.post(&submit_url).json(&body).send(), check_cancel)
            .await?
            .map_err(|err| {
                error_ui::err(
                    "BIGBEAR_DISCONNECTED",
                    format!("无法连接比格熊本地服务，请确认比格熊仍在运行：{err}"),
                )
            })?;
        let status = resp.status().as_u16();
        let text = resp.text().await.unwrap_or_default();
        if status == 409 {
            let retry_ms = serde_json::from_str::<Value>(&text)
                .ok()
                .and_then(|v| v.get("retryAfterMs").and_then(Value::as_u64))
                .unwrap_or(1000)
                .clamp(200, 5000);
            if let Some(cb) = on_stream {
                cb(StreamEvent::stage("waiting_body"));
            }
            sleep_cancellable(Duration::from_millis(retry_ms), check_cancel).await?;
            continue;
        }
        if status == 400 && !retried_minimal && use_params != *minimal_params {
            retried_minimal = true;
            use_params = minimal_params.clone();
            continue;
        }
        if status < 200 || status >= 300 {
            return Err(parse_gateway_http_error(status, &text));
        }
        let v: Value = serde_json::from_str(&text)
            .map_err(|_| error_ui::err("BIGBEAR_BAD_RESPONSE", "比格熊返回了无效的作业响应。"))?;
        let Some(id) = v.get("jobId").and_then(Value::as_str).map(str::to_string) else {
            return Err(error_ui::err("BIGBEAR_BAD_RESPONSE", "比格熊未返回作业编号。"));
        };
        break id;
    };

    let query_url = format!("{base_url}/v1/jobs/{job_id}");
    loop {
        if let Err(cancel_err) = (check_cancel)() {
            let cancel_url = format!("{base_url}/v1/jobs/{job_id}/cancel");
            let _ = client.post(&cancel_url).send().await;
            return Err(cancel_err);
        }
        let resp = await_cancellable(client.get(&query_url).send(), check_cancel)
            .await?
            .map_err(|err| {
                error_ui::err(
                    "BIGBEAR_DISCONNECTED",
                    format!("查询比格熊推理结果失败：{err}"),
                )
            })?;
        let status = resp.status().as_u16();
        let text = resp.text().await.unwrap_or_default();
        if status < 200 || status >= 300 {
            return Err(parse_gateway_http_error(status, &text));
        }
        let job: Value = serde_json::from_str(&text)
            .map_err(|_| error_ui::err("BIGBEAR_BAD_RESPONSE", "比格熊作业状态格式无效。"))?;
        match job.get("status").and_then(Value::as_str).unwrap_or("") {
            "queued" | "running" => {
                if let Some(cb) = on_stream {
                    cb(StreamEvent::stage("waiting_body"));
                }
                sleep_cancellable(Duration::from_millis(POLL_INTERVAL_MS), check_cancel).await?;
            }
            "succeeded" => {
                let result = job.get("result").cloned().unwrap_or(Value::Null);
                let content = result
                    .pointer("/message/content")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                let finish_reason = result
                    .get("finishReason")
                    .and_then(Value::as_str)
                    .map(str::to_string);
                if let Some(cb) = on_stream {
                    let mut preview = StreamPreviewExtractor::new();
    let mut received_chars = 0u64;
                    if let Some(display) = preview.push(&content) {
                        received_chars = received_chars.saturating_add(display.chars().count() as u64);
                        cb(StreamEvent::delta_text(display, received_chars));
                    }
                }
                return Ok(TextReply {
                    content,
                    finish_reason,
                    raw_json: Some(result),
                });
            }
            "cancelled" => return Err(error_ui::cancelled()),
            "timed_out" => return Err(error_ui::timeout()),
            _ => {
                let code = job
                    .pointer("/error/code")
                    .and_then(Value::as_str)
                    .unwrap_or("BIGBEAR_EXEC");
                let msg = job
                    .pointer("/error/userSpeech")
                    .and_then(Value::as_str)
                    .or_else(|| job.pointer("/error/message").and_then(Value::as_str))
                    .unwrap_or("比格熊文本模型调用失败");
                return Err(error_ui::err(code, msg));
            }
        }
    }
}

fn parse_gateway_http_error(status: u16, body: &str) -> OptimizeError {
    if let Ok(v) = serde_json::from_str::<Value>(body) {
        let code = v
            .get("code")
            .and_then(Value::as_str)
            .unwrap_or("BIGBEAR_HTTP_ERROR");
        if let Some(msg) = v
            .get("userSpeech")
            .and_then(Value::as_str)
            .or_else(|| v.get("message").and_then(Value::as_str))
        {
            return error_ui::err(code, msg);
        }
    }
    error_ui::err(
        "BIGBEAR_HTTP_ERROR",
        format!("比格熊本地服务返回异常（HTTP {status}）。"),
    )
}

async fn await_cancellable<T>(
    fut: impl std::future::Future<Output = T>,
    check_cancel: fn() -> Result<(), OptimizeError>,
) -> Result<T, OptimizeError> {
    tokio::pin!(fut);
    let mut tick = tokio::time::interval(Duration::from_millis(50));
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        tokio::select! {
            _ = tick.tick() => {
                (check_cancel)()?;
            }
            out = &mut fut => {
                return Ok(out);
            }
        }
    }
}

async fn sleep_cancellable(
    dur: Duration,
    check_cancel: fn() -> Result<(), OptimizeError>,
) -> Result<(), OptimizeError> {
    await_cancellable(tokio::time::sleep(dur), check_cancel).await?;
    (check_cancel)()
}

fn flatten_transport_text(content: &TextTransportContent) -> String {
    match content {
        TextTransportContent::Text(text) => text.clone(),
        TextTransportContent::Parts(parts) => parts
            .iter()
            .filter_map(|part| match part {
                LlmContentPart::Text { text } => Some(text.as_str()),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join("\n"),
    }
}

/// Incrementally extracts the human-readable prompt text from streaming LLM deltas.
///
/// When the model streams a structured optimization JSON object (`{"body": "...", ...}`),
/// this strips the JSON envelope and unescapes characters in real time so the UI displays
/// clean streaming prompt text instead of raw JSON syntax. For non-JSON plain text, deltas
/// pass through unchanged.
pub struct StreamPreviewExtractor {
    mode: PreviewMode,
    raw: String,
    json_cursor: usize,
    pending_escape: bool,
    unicode_buf: Option<String>,
    pending_high_surrogate: Option<u16>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PreviewMode {
    Detecting,
    PlainText,
    SearchingJsonField,
    StreamingJsonString,
    DoneJsonString,
}

const TARGET_JSON_KEYS: &[&str] = &[
    "\"body\"",
    "\"optimizedPrompt\"",
    "\"finalPrompt\"",
    "\"prompt\"",
];

impl Default for StreamPreviewExtractor {
    fn default() -> Self {
        Self::new()
    }
}

impl StreamPreviewExtractor {
    pub fn new() -> Self {
        Self {
            mode: PreviewMode::Detecting,
            raw: String::new(),
            json_cursor: 0,
            pending_escape: false,
            unicode_buf: None,
            pending_high_surrogate: None,
        }
    }

    pub fn push(&mut self, delta: &str) -> Option<String> {
        if delta.is_empty() {
            return None;
        }
        self.raw.push_str(delta);
        match self.mode {
            PreviewMode::PlainText => Some(delta.to_string()),
            PreviewMode::DoneJsonString => None,
            PreviewMode::Detecting => {
                let trimmed = self.raw.trim_start();
                if trimmed.is_empty() {
                    return None;
                }
                if trimmed.starts_with('{') {
                    self.mode = PreviewMode::SearchingJsonField;
                    self.advance_json()
                } else if trimmed.starts_with("```") {
                    if let Some(nl) = trimmed.find('\n') {
                        let after = trimmed[nl + 1..].trim_start();
                        if after.is_empty() {
                            return None;
                        }
                        if after.starts_with('{') {
                            self.mode = PreviewMode::SearchingJsonField;
                            self.advance_json()
                        } else {
                            self.mode = PreviewMode::PlainText;
                            Some(self.raw.clone())
                        }
                    } else if trimmed.len() > 16 {
                        self.mode = PreviewMode::PlainText;
                        Some(self.raw.clone())
                    } else {
                        None
                    }
                } else {
                    self.mode = PreviewMode::PlainText;
                    Some(self.raw.clone())
                }
            }
            PreviewMode::SearchingJsonField | PreviewMode::StreamingJsonString => {
                self.advance_json()
            }
        }
    }

    fn advance_json(&mut self) -> Option<String> {
        if self.mode == PreviewMode::SearchingJsonField {
            if let Some(start_idx) = find_target_json_string_start(&self.raw) {
                self.json_cursor = start_idx;
                self.mode = PreviewMode::StreamingJsonString;
            } else {
                return None;
            }
        }
        if self.mode != PreviewMode::StreamingJsonString {
            return None;
        }
        let mut out = String::new();
        let slice = &self.raw[self.json_cursor..];
        let mut consumed = 0usize;
        for ch in slice.chars() {
            consumed += ch.len_utf8();
            if let Some(ref mut hex) = self.unicode_buf {
                hex.push(ch);
                if hex.len() == 4 {
                    if let Ok(code) = u16::from_str_radix(hex, 16) {
                        if let Some(high) = self.pending_high_surrogate.take() {
                            if (0xDC00..=0xDFFF).contains(&code) {
                                let combined = 0x10000
                                    + (((u32::from(high) - 0xD800) << 10)
                                        | (u32::from(code) - 0xDC00));
                                if let Some(decoded) = char::from_u32(combined) {
                                    out.push(decoded);
                                }
                            }
                        } else if (0xD800..=0xDBFF).contains(&code) {
                            self.pending_high_surrogate = Some(code);
                        } else if let Some(decoded) = char::from_u32(u32::from(code)) {
                            out.push(decoded);
                        }
                    }
                    self.unicode_buf = None;
                }
                continue;
            }
            if self.pending_escape {
                self.pending_escape = false;
                match ch {
                    '"' => out.push('"'),
                    '\\' => out.push('\\'),
                    '/' => out.push('/'),
                    'n' => out.push('\n'),
                    'r' => out.push('\r'),
                    't' => out.push('\t'),
                    'b' => out.push('\u{0008}'),
                    'f' => out.push('\u{000C}'),
                    'u' => self.unicode_buf = Some(String::with_capacity(4)),
                    other => out.push(other),
                }
                continue;
            }
            match ch {
                '\\' => self.pending_escape = true,
                '"' => {
                    self.mode = PreviewMode::DoneJsonString;
                    break;
                }
                other => out.push(other),
            }
        }
        self.json_cursor += consumed;
        if out.is_empty() {
            None
        } else {
            Some(out)
        }
    }
}

fn find_target_json_string_start(raw: &str) -> Option<usize> {
    let mut best: Option<usize> = None;
    for key in TARGET_JSON_KEYS {
        let mut search_from = 0usize;
        while let Some(rel) = raw[search_from..].find(key) {
            let after_key = search_from + rel + key.len();
            let rest = &raw[after_key..];
            let ws1 = rest.len() - rest.trim_start().len();
            let after_ws1 = &rest[ws1..];
            if let Some(after_colon) = after_ws1.strip_prefix(':') {
                let ws2 = after_colon.len() - after_colon.trim_start().len();
                let after_ws2 = &after_colon[ws2..];
                if after_ws2.starts_with('"') {
                    let value_start = after_key + ws1 + 1 + ws2 + 1;
                    best = Some(best.map_or(value_start, |prev| prev.min(value_start)));
                    break;
                }
            }
            search_from = after_key;
        }
    }
    best
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::Mutex;
    use std::thread;

    #[test]
    fn preview_extractor_streams_json_body_cleanly_across_split_escapes() {
        let mut ex = StreamPreviewExtractor::new();
        let chunks = [
            "{\"bo",
            "dy\": \"清晨",
            "阳光\\",
            "n穿过\\\"窗",
            "户\\\"\\u4f60",
            "好\", \"passed\": true, \"continue\": false}",
        ];
        let mut out = String::new();
        for c in chunks {
            if let Some(piece) = ex.push(c) {
                out.push_str(&piece);
            }
        }
        assert_eq!(out, "清晨阳光\n穿过\"窗户\"你好");
    }

    #[test]
    fn preview_extractor_passes_plain_text_through() {
        let mut ex = StreamPreviewExtractor::new();
        assert_eq!(ex.push("第一段").as_deref(), Some("第一段"));
        assert_eq!(ex.push("第二段").as_deref(), Some("第二段"));
    }

    #[test]
    fn probe_and_sse_stream_work_against_loopback_gateway() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let base_url = format!("http://127.0.0.1:{}", addr.port());
        let received_requests = Arc::new(Mutex::new(Vec::<String>::new()));
        let req_log = Arc::clone(&received_requests);

        let server = thread::spawn(move || {
            for _ in 0..3 {
                let (mut stream, _) = listener.accept().unwrap();
                let mut buf = [0u8; 8192];
                let n = stream.read(&mut buf).unwrap_or(0);
                let raw = String::from_utf8_lossy(&buf[..n]).to_string();
                let first_line = raw.lines().next().unwrap_or("").to_string();
                req_log.lock().unwrap().push(raw.clone());

                if first_line.starts_with("GET /v1/health ") {
                    let body = r#"{"identity":"capability-gateway","apiVersion":"1.0.0","status":"ok"}"#;
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        body.len(),
                        body
                    );
                    stream.write_all(resp.as_bytes()).unwrap();
                } else if first_line.starts_with("GET /v1/catalog/models?capability=llm.chat ") {
                    let body = json!({
                        "models": [
                            {
                                "id": "m-default",
                                "bindingId": "b-1",
                                "provider": "text_vendor_adapter",
                                "displayName": "MiniMax-M3",
                                "accountName": "主力账号",
                                "supportsVision": false,
                                "isDefault": true
                            },
                            {
                                "id": "m-alt",
                                "bindingId": "b-2",
                                "provider": "text_openai_compat",
                                "displayName": "DeepSeek-V3",
                                "isDefault": false
                            }
                        ],
                        "selectMode": "modelId",
                        "supportsStream": true,
                        "emptyReason": null
                    })
                    .to_string();
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        body.len(),
                        body
                    );
                    stream.write_all(resp.as_bytes()).unwrap();
                } else if first_line.starts_with("POST /v1/llm/chat/stream ") {
                    let header = "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream; charset=utf-8\r\nConnection: close\r\n\r\n";
                    stream.write_all(header.as_bytes()).unwrap();
                    let events = [
                        "event: status\ndata: {\"kind\":\"dispatched\"}\n\n",
                        "event: delta\ndata: {\"text\":\"{\\\"body\\\": \\\"流式\"}\n\n",
                        "event: delta\ndata: {\"text\":\"提示词\\\", \\\"passed\\\": true, \\\"continue\\\": false, \\\"feedback\\\": \\\"\\\"}\"}\n\n",
                        "event: done\ndata: {\"message\":{\"role\":\"assistant\",\"content\":\"{\\\"body\\\": \\\"流式提示词\\\", \\\"passed\\\": true, \\\"continue\\\": false, \\\"feedback\\\": \\\"\\\"}\"},\"finishReason\":\"stop\"}\n\n",
                    ];
                    for ev in events {
                        stream.write_all(ev.as_bytes()).unwrap();
                        stream.flush().unwrap();
                    }
                }
            }
        });

        let probe = probe_gateway(Some(&base_url));
        assert!(probe.connected);
        assert!(probe.available);
        assert!(probe.supports_stream);
        assert_eq!(probe.models.len(), 2);
        assert_eq!(probe.models[0].display_name, "MiniMax-M3");
        assert_eq!(probe.models[1].display_name, "DeepSeek-V3");

        let deltas = Arc::new(Mutex::new(Vec::<String>::new()));
        let deltas_ref = Arc::clone(&deltas);
        let cb: StreamCallback = Arc::new(move |ev| {
            if ev.kind == "delta" {
                deltas_ref.lock().unwrap().push(ev.text);
            }
        });
        let messages = vec![TextTransportMessage {
            role: "user".into(),
            content: TextTransportContent::Text("写一句提示词".into()),
            reasoning_content: None,
        }];
        let schema = json!({"type": "object", "required": ["body"]});
        let reply = complete_via_bigbear(BigBearChatRequest {
            base_url: &base_url,
            binding_id: Some("b-2"),
            model_id: Some("m-alt"),
            messages: &messages,
            json_mode: true,
            output_schema: Some(&schema),
            max_output_tokens: Some(1024),
            enable_thinking: Some(true),
            thinking_effort: Some("high"),
            supports_stream: true,
            timeout_secs: Some(10),
            check_cancel: || Ok(()),
            on_stream: Some(&cb),
        })
        .unwrap();

        server.join().unwrap();
        assert_eq!(deltas.lock().unwrap().join(""), "流式提示词");
        assert!(reply.content.contains("流式提示词"));
        assert_eq!(reply.finish_reason.as_deref(), Some("stop"));
        let stream_req = received_requests.lock().unwrap()[2].clone();
        assert!(stream_req.contains("\"bindingId\":\"b-2\""));
        assert!(stream_req.contains("\"modelId\":\"m-alt\""));
        assert!(stream_req.contains("\"jsonMode\":true"));
        assert!(!stream_req.to_ascii_lowercase().contains("\norigin:"));
    }
}
