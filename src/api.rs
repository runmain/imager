//! 上游 HTTP 调用：模型列表、生图、图片下载、标题与聊天（OpenAI `/responses` 或 Anthropic `/messages`）。

use std::io::{BufRead, BufReader, Cursor};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use reqwest::blocking::{Client, RequestBuilder, Response};
use serde_json::{Value, json};

use crate::db::{ChatMessage, NewAttachment, ProviderKind, Role, Status};
use crate::extract::{self, SourceKind};
use crate::storage::{self, AttachmentKind};

pub const GENERATION_TIMEOUT_SECS: u64 = 300;
pub const TITLE_TIMEOUT_SECS: u64 = 60;
pub const CHAT_TIMEOUT_SECS: u64 = 300;
pub const ANTHROPIC_VERSION: &str = "2023-06-01";
/// Anthropic Messages 必填的输出上限：只限制单次回复长度，不影响上下文窗口；取主流模型均支持的值。
pub const ANTHROPIC_MAX_TOKENS: u32 = 8192;
const MODELS_TIMEOUT_SECS: u64 = 60;
const ERROR_BODY_CHARS: usize = 2000;
const MODELS_ERROR_CHARS: usize = 500;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GenerateRequest {
    pub model: String,
    pub prompt: String,
    pub size: String,
    pub n: u8,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EditRequest {
    pub model: String,
    pub prompt: String,
    pub size: String,
    pub n: u8,
    pub references: Vec<PathBuf>,
    pub mask: Option<PathBuf>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ChatImageOutcome {
    pub outcome: GenerationOutcome,
    pub assistant_text: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SavedImage {
    pub path: PathBuf,
    pub format: String,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub source_field: String,
    pub origin: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct GenerationOutcome {
    pub http_status: Option<u16>,
    /// 已把 base64 值替换为占位描述的响应体。
    pub response_body: Option<String>,
    pub images: Vec<SavedImage>,
    pub failures: Vec<String>,
    pub error: Option<String>,
}

/// 拼接地址：去掉 base 尾部 `/` 与 path 开头 `/`，避免出现 `//`。
pub fn join_url(base: &str, path: &str) -> String {
    format!(
        "{}/{}",
        base.trim().trim_end_matches('/'),
        path.trim_start_matches('/')
    )
}

pub fn generation_body(req: &GenerateRequest) -> Value {
    json!({
        "model": req.model,
        "prompt": req.prompt,
        "n": req.n.clamp(1, 4),
        "size": req.size,
        "response_format": "b64_json",
    })
}

fn truncate(s: &str, max: usize) -> String {
    let mut out: String = s.chars().take(max).collect();
    if s.chars().nth(max).is_some() {
        out.push('…');
    }
    out
}

fn client(timeout_secs: u64) -> Result<Client, String> {
    Client::builder()
        .timeout(Duration::from_secs(timeout_secs))
        .build()
        .map_err(|err| format!("无法创建 HTTP 客户端：{err}"))
}

/// 网络层错误描述；reqwest 的错误文本只含 URL，不含请求头中的 Key。
fn net_error(err: &reqwest::Error, timeout_secs: u64) -> String {
    if err.is_timeout() {
        format!("请求超时：接口 {timeout_secs} 秒内未响应")
    } else {
        format!("网络错误：{err}")
    }
}

/// 按供应商类型附加鉴权头。
fn authorize(req: RequestBuilder, kind: ProviderKind, key: &str) -> RequestBuilder {
    match kind {
        ProviderKind::OpenAI | ProviderKind::OpenAIChat => req.bearer_auth(key),
        ProviderKind::Anthropic => req
            .header("x-api-key", key)
            .header("anthropic-version", ANTHROPIC_VERSION),
    }
}

fn read_text(resp: Response) -> Result<(u16, String), String> {
    let status = resp.status().as_u16();
    let text = resp.text().map_err(|err| format!("读取响应失败：{err}"))?;
    Ok((status, text))
}

pub fn list_models(kind: ProviderKind, base: &str, key: &str) -> Result<Vec<String>, String> {
    let req = client(MODELS_TIMEOUT_SECS)?.get(join_url(base, "/models"));
    let resp = authorize(req, kind, key)
        .send()
        .map_err(|err| net_error(&err, MODELS_TIMEOUT_SECS))?;
    let (status, text) = read_text(resp)?;
    if !(200..300).contains(&status) {
        return Err(format!(
            "HTTP {status}: {}",
            truncate(&text, MODELS_ERROR_CHARS)
        ));
    }
    let json: Value = serde_json::from_str(&text)
        .map_err(|_| format!("模型列表不是 JSON：{}", truncate(&text, MODELS_ERROR_CHARS)))?;
    let ids: Vec<String> = json
        .get("data")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(|m| m.get("id").and_then(Value::as_str))
                .map(String::from)
                .collect()
        })
        .unwrap_or_default();
    if ids.is_empty() {
        return Err(format!(
            "返回中没有模型：{}",
            truncate(&text, MODELS_ERROR_CHARS)
        ));
    }
    Ok(ids)
}

fn download(client: &Client, url: &str) -> Result<(Vec<u8>, String), String> {
    let resp = client.get(url).send().map_err(|err| {
        format!(
            "下载失败：{} {url}",
            net_error(&err, GENERATION_TIMEOUT_SECS)
        )
    })?;
    let status = resp.status().as_u16();
    if !(200..300).contains(&status) {
        return Err(format!("下载失败：HTTP {status} {url}"));
    }
    let content_type = resp
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("未知类型")
        .to_string();
    let bytes = resp
        .bytes()
        .map_err(|err| format!("下载失败：{err} {url}"))?;
    Ok((bytes.to_vec(), content_type))
}

fn dimensions(bytes: &[u8]) -> (Option<u32>, Option<u32>) {
    image::ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .ok()
        .and_then(|r| r.into_dimensions().ok())
        .map_or((None, None), |(w, h)| (Some(w), Some(h)))
}

fn process_generation_response(
    http: &Client,
    status: u16,
    text: String,
    image_dir: &Path,
) -> GenerationOutcome {
    let mut out = GenerationOutcome {
        http_status: Some(status),
        ..Default::default()
    };
    if !(200..300).contains(&status) {
        out.error = Some(format!(
            "HTTP {status}: {}",
            truncate(&text, ERROR_BODY_CHARS)
        ));
        out.response_body = Some(text);
        return out;
    }

    let candidates = extract::extract_candidates(&text);
    let mut replacements = Vec::new();
    for cand in &candidates {
        let fetched = match cand.kind {
            SourceKind::Base64 => storage::decode_base64(&cand.value).map(|b| (b, None)),
            SourceKind::Url => download(http, &cand.value).map(|(b, ct)| (b, Some(ct))),
        };
        let saved = fetched.and_then(|(bytes, content_type)| {
            let format = storage::detect_format(&bytes).ok_or_else(|| match &content_type {
                Some(ct) => format!("不是图片：{ct} {}", cand.value),
                None => format!("不是图片：{} 字段解码后不是 png/jpg/webp/gif", cand.field),
            })?;
            let stamp = chrono::Local::now().format("%Y%m%d%H%M%S%3f").to_string();
            let path = storage::save_image(image_dir, &bytes, format, &stamp)?;
            Ok((bytes.len(), format, path, dimensions(&bytes)))
        });
        match saved {
            Ok((len, format, path, (width, height))) => {
                if cand.kind == SourceKind::Base64 {
                    replacements.push((
                        cand.value.clone(),
                        format!("<base64 {len} bytes -> {}>", path.display()),
                    ));
                }
                out.images.push(SavedImage {
                    path,
                    format: format.name().to_string(),
                    width,
                    height,
                    source_field: cand.field.clone(),
                    origin: (cand.kind == SourceKind::Url).then(|| cand.value.clone()),
                });
            }
            Err(reason) => {
                if cand.kind == SourceKind::Base64 {
                    replacements.push((
                        cand.value.clone(),
                        format!("<base64 {} chars, not saved>", cand.value.len()),
                    ));
                }
                out.failures.push(reason);
            }
        }
    }
    out.response_body = Some(extract::redact(&text, &replacements));
    if out.images.is_empty() {
        out.error = Some(if candidates.is_empty() {
            "返回中没有图片".to_string()
        } else {
            "返回中的图片全部获取失败".to_string()
        });
    }
    out
}

fn detect_file_mime(bytes: &[u8], path: &Path) -> &'static str {
    if let Some(fmt) = storage::detect_format(bytes) {
        return match fmt {
            storage::ImageFormat::Png => "image/png",
            storage::ImageFormat::Jpeg => "image/jpeg",
            storage::ImageFormat::Webp => "image/webp",
            storage::ImageFormat::Gif => "image/gif",
        };
    }
    match path
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase())
        .as_deref()
    {
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("webp") => "image/webp",
        Some("gif") => "image/gif",
        _ => "image/png",
    }
}

fn build_edit_form(
    req: &EditRequest,
    include_response_format: bool,
) -> Result<reqwest::blocking::multipart::Form, String> {
    let mut form = reqwest::blocking::multipart::Form::new()
        .text("model", req.model.clone())
        .text("prompt", req.prompt.clone())
        .text("size", req.size.clone())
        .text("n", req.n.clamp(1, 4).to_string());
    if include_response_format {
        form = form.text("response_format", "b64_json");
    }

    let is_multiple = req.references.len() > 1;
    for path in &req.references {
        let bytes = std::fs::read(path)
            .map_err(|e| format!("无法读取参考图文件 {}：{e}", path.display()))?;
        let mime = detect_file_mime(&bytes, path);
        let fname = path
            .file_name()
            .and_then(|f| f.to_str())
            .unwrap_or("image.png")
            .to_string();
        let part = reqwest::blocking::multipart::Part::bytes(bytes)
            .file_name(fname)
            .mime_str(mime)
            .map_err(|e| format!("无法构建参考图 multipart 数据：{e}"))?;
        let field_name = if is_multiple { "image[]" } else { "image" };
        form = form.part(field_name, part);
    }

    if let Some(ref mask_path) = req.mask {
        let bytes = std::fs::read(mask_path)
            .map_err(|e| format!("无法读取蒙版文件 {}：{e}", mask_path.display()))?;
        let fname = mask_path
            .file_name()
            .and_then(|f| f.to_str())
            .unwrap_or("mask.png")
            .to_string();
        let part = reqwest::blocking::multipart::Part::bytes(bytes)
            .file_name(fname)
            .mime_str("image/png")
            .map_err(|e| format!("无法构建蒙版 multipart 数据：{e}"))?;
        form = form.part("mask", part);
    }

    Ok(form)
}

pub fn edit_images(
    base: &str,
    key: &str,
    req: &EditRequest,
    image_dir: &Path,
) -> GenerationOutcome {
    let mut out = GenerationOutcome::default();
    if req.references.is_empty() {
        out.error = Some("请先添加至少一张参考图".to_string());
        return out;
    }

    let http = match client(GENERATION_TIMEOUT_SECS) {
        Ok(c) => c,
        Err(err) => {
            out.error = Some(err);
            return out;
        }
    };

    let url = join_url(base, "/images/edits");
    let send_once = |include_rf: bool| -> Result<(u16, String), String> {
        let form = build_edit_form(req, include_rf)?;
        let resp = http
            .post(&url)
            .bearer_auth(key)
            .multipart(form)
            .send()
            .map_err(|err| net_error(&err, GENERATION_TIMEOUT_SECS))?;
        read_text(resp)
    };

    let (mut status, mut text) = match send_once(true) {
        Ok(v) => v,
        Err(err) => {
            out.error = Some(err);
            return out;
        }
    };
    // gpt-image-* 等官方/兼容接口拒绝 response_format 参数，遇 400 自动去掉该字段重试一次。
    if status == 400 && text.to_ascii_lowercase().contains("response_format") {
        match send_once(false) {
            Ok(v) => {
                status = v.0;
                text = v.1;
            }
            Err(err) => {
                out.error = Some(err);
                return out;
            }
        }
    }
    let mut out = process_generation_response(&http, status, text, image_dir);
    // 部分中转站会在 /images/edits 响应中把输入参考图原样回传到 data[] 里导致返回张数超过 n；
    // 当返回张数超过请求的 n 且同时存在新图时，过滤掉原样回传的参考图副本。
    if out.images.len() > usize::from(req.n.clamp(1, 4)) {
        let input_blobs: Vec<Vec<u8>> = req
            .references
            .iter()
            .filter_map(|p| std::fs::read(p).ok())
            .collect();
        let kept: Vec<SavedImage> = out
            .images
            .iter()
            .filter(|img| {
                std::fs::read(&img.path)
                    .map(|b| !input_blobs.iter().any(|src| src == &b))
                    .unwrap_or(true)
            })
            .cloned()
            .collect();
        if !kept.is_empty() && kept.len() < out.images.len() {
            for img in &out.images {
                if !kept.iter().any(|k| k.path == img.path) {
                    let _ = std::fs::remove_file(&img.path);
                }
            }
            out.images = kept;
        }
    }
    out
}

pub fn generate_images_via_chat(
    kind: ProviderKind,
    base: &str,
    key: &str,
    model: &str,
    history: &[ChatTurn],
    image_dir: &Path,
) -> ChatImageOutcome {
    let mut outcome = ChatImageOutcome::default();
    let (mut wire_body, _) =
        match chat_body_multimodal(kind, model, "", history, &ChatParams::default()) {
            Ok(b) => b,
            Err(e) => {
                outcome.outcome.error = Some(e);
                return outcome;
            }
        };

    wire_body["stream"] = json!(false);
    if let Some(obj) = wire_body.as_object_mut() {
        obj.remove("stream_options");
    }
    match kind {
        ProviderKind::OpenAI => {
            wire_body["tools"] = json!([{ "type": "image_generation" }]);
        }
        ProviderKind::OpenAIChat => {
            wire_body["modalities"] = json!(["image", "text"]);
        }
        ProviderKind::Anthropic => {}
    }

    let path = match kind {
        ProviderKind::OpenAI => "/responses",
        ProviderKind::OpenAIChat => "/chat/completions",
        ProviderKind::Anthropic => "/messages",
    };

    let http = match client(GENERATION_TIMEOUT_SECS) {
        Ok(c) => c,
        Err(err) => {
            outcome.outcome.error = Some(err);
            return outcome;
        }
    };

    let url = join_url(base, path);
    let send_chat_img = |body: &Value| -> Result<(u16, String), String> {
        let req = http.post(&url).json(body);
        let resp = authorize(req, kind, key)
            .send()
            .map_err(|err| net_error(&err, GENERATION_TIMEOUT_SECS))?;
        read_text(resp)
    };

    let (mut status, mut text) = match send_chat_img(&wire_body) {
        Ok(v) => v,
        Err(err) => {
            outcome.outcome.error = Some(err);
            return outcome;
        }
    };
    if kind == ProviderKind::OpenAIChat
        && status == 400
        && text.to_ascii_lowercase().contains("modalities")
    {
        if let Some(obj) = wire_body.as_object_mut() {
            obj.remove("modalities");
        }
        match send_chat_img(&wire_body) {
            Ok(v) => {
                status = v.0;
                text = v.1;
            }
            Err(err) => {
                outcome.outcome.error = Some(err);
                return outcome;
            }
        }
    }

    outcome.outcome.http_status = Some(status);
    if !(200..300).contains(&status) {
        outcome.outcome.error = Some(format!(
            "HTTP {status}: {}",
            truncate(&text, ERROR_BODY_CHARS)
        ));
        outcome.outcome.response_body = Some(text);
        return outcome;
    }

    // 2xx response
    let candidates = extract::extract_candidates(&text);
    let mut replacements = Vec::new();
    for cand in &candidates {
        let fetched = match cand.kind {
            SourceKind::Base64 => storage::decode_base64(&cand.value).map(|b| (b, None)),
            SourceKind::Url => download(&http, &cand.value).map(|(b, ct)| (b, Some(ct))),
        };
        let saved = fetched.and_then(|(bytes, content_type)| {
            let format = storage::detect_format(&bytes).ok_or_else(|| match &content_type {
                Some(ct) => format!("不是图片：{ct} {}", cand.value),
                None => format!("不是图片：{} 字段解码后不是 png/jpg/webp/gif", cand.field),
            })?;
            let stamp = chrono::Local::now().format("%Y%m%d%H%M%S%3f").to_string();
            let path = storage::save_image(image_dir, &bytes, format, &stamp)?;
            Ok((bytes.len(), format, path, dimensions(&bytes)))
        });
        match saved {
            Ok((len, format, path, (width, height))) => {
                if cand.kind == SourceKind::Base64 {
                    replacements.push((
                        cand.value.clone(),
                        format!("<base64 {len} bytes -> {}>", path.display()),
                    ));
                }
                outcome.outcome.images.push(SavedImage {
                    path,
                    format: format.name().to_string(),
                    width,
                    height,
                    source_field: cand.field.clone(),
                    origin: (cand.kind == SourceKind::Url).then(|| cand.value.clone()),
                });
            }
            Err(reason) => {
                if cand.kind == SourceKind::Base64 {
                    replacements.push((
                        cand.value.clone(),
                        format!("<base64 {} chars, not saved>", cand.value.len()),
                    ));
                }
                outcome.outcome.failures.push(reason);
            }
        }
    }
    outcome.outcome.response_body = Some(extract::redact(&text, &replacements));

    let prose_text = match kind {
        ProviderKind::OpenAI => parse_responses_text(&text),
        ProviderKind::OpenAIChat => parse_chat_completions_text(&text),
        ProviderKind::Anthropic => parse_messages_text(&text),
    };
    let cleaned = prose_text
        .map(|t| extract::strip_image_data_uris(&t))
        .unwrap_or_default();
    let cleaned_trimmed = cleaned.trim();
    outcome.assistant_text = (!cleaned_trimmed.is_empty()).then(|| cleaned_trimmed.to_string());

    if outcome.outcome.images.is_empty() && outcome.assistant_text.is_none() {
        outcome.outcome.error = Some("返回中没有图片或文本".into());
    }

    outcome
}
pub fn generate_images(
    base: &str,
    key: &str,
    req: &GenerateRequest,
    image_dir: &Path,
) -> GenerationOutcome {
    let mut out = GenerationOutcome::default();
    let http = match client(GENERATION_TIMEOUT_SECS) {
        Ok(c) => c,
        Err(err) => {
            out.error = Some(err);
            return out;
        }
    };
    let url = join_url(base, "/images/generations");
    let mut body = generation_body(req);
    let send_gen = |payload: &Value| -> Result<(u16, String), String> {
        let resp = http
            .post(&url)
            .bearer_auth(key)
            .json(payload)
            .send()
            .map_err(|err| net_error(&err, GENERATION_TIMEOUT_SECS))?;
        read_text(resp)
    };
    let (mut status, mut text) = match send_gen(&body) {
        Ok(v) => v,
        Err(err) => {
            out.error = Some(err);
            return out;
        }
    };
    if status == 400 && text.to_ascii_lowercase().contains("response_format") {
        if let Some(obj) = body.as_object_mut() {
            obj.remove("response_format");
        }
        match send_gen(&body) {
            Ok(v) => {
                status = v.0;
                text = v.1;
            }
            Err(err) => {
                out.error = Some(err);
                return out;
            }
        }
    }
    process_generation_response(&http, status, text, image_dir)
}

/// 解析 `/responses` 返回文本：优先顶层 `output_text`，否则拼接 `output[].content[]` 中的 `output_text`。
pub fn parse_responses_text(body: &str) -> Option<String> {
    let json: Value = serde_json::from_str(body).ok()?;
    if let Some(t) = json
        .get("output_text")
        .and_then(Value::as_str)
        .filter(|t| !t.trim().is_empty())
    {
        return Some(t.to_string());
    }
    let text: String = json
        .get("output")?
        .as_array()?
        .iter()
        .filter(|item| item.get("type").and_then(Value::as_str) == Some("message"))
        .filter_map(|item| item.get("content").and_then(Value::as_array))
        .flatten()
        .filter(|c| c.get("type").and_then(Value::as_str) == Some("output_text"))
        .filter_map(|c| c.get("text").and_then(Value::as_str))
        .collect();
    (!text.trim().is_empty()).then_some(text)
}

/// 解析 Anthropic Messages 非流式返回：拼接 `content[]` 中 `type == "text"` 的文本。
pub fn parse_messages_text(body: &str) -> Option<String> {
    let json: Value = serde_json::from_str(body).ok()?;
    let text: String = json
        .get("content")?
        .as_array()?
        .iter()
        .filter(|c| c.get("type").and_then(Value::as_str) == Some("text"))
        .filter_map(|c| c.get("text").and_then(Value::as_str))
        .collect();
    (!text.trim().is_empty()).then_some(text)
}

/// 解析 `/chat/completions` 返回的非流式 JSON 中的文本。
fn parse_chat_completions_text(text: &str) -> Option<String> {
    let json: Value = serde_json::from_str(text).ok()?;
    let content = json
        .pointer("/choices/0/message/content")
        .and_then(Value::as_str);
    if let Some(c) = content
        && !c.trim().is_empty()
    {
        return Some(c.to_string());
    }
    let reasoning = json
        .pointer("/choices/0/message/reasoning_content")
        .or_else(|| json.pointer("/choices/0/message/reasoning"))
        .and_then(Value::as_str);
    if let Some(r) = reasoning
        && !r.trim().is_empty()
    {
        return Some(r.to_string());
    }
    None
}

/// 生成标题：OpenAI 走 `/responses`，OpenAIChat 走 `/chat/completions`，Anthropic 走 `/messages`（均为非流式）。
pub fn generate_title(
    kind: ProviderKind,
    base: &str,
    key: &str,
    model: &str,
    input: &str,
) -> Result<String, String> {
    let (path, body) = match kind {
        ProviderKind::OpenAI => ("/responses", json!({ "model": model, "input": input })),
        ProviderKind::OpenAIChat => (
            "/chat/completions",
            json!({
                "model": model,
                "stream": false,
                "messages": [{ "role": "user", "content": input }],
            }),
        ),
        ProviderKind::Anthropic => (
            "/messages",
            json!({
                "model": model,
                "max_tokens": 256,
                "messages": [{ "role": "user", "content": [{ "type": "text", "text": input }] }],
            }),
        ),
    };
    let req = client(TITLE_TIMEOUT_SECS)?
        .post(join_url(base, path))
        .json(&body);
    let resp = authorize(req, kind, key)
        .send()
        .map_err(|err| net_error(&err, TITLE_TIMEOUT_SECS))?;
    let (status, text) = read_text(resp)?;
    if !(200..300).contains(&status) {
        return Err(format!(
            "HTTP {status}: {}",
            truncate(&text, MODELS_ERROR_CHARS)
        ));
    }
    let parsed = match kind {
        ProviderKind::OpenAI => parse_responses_text(&text),
        ProviderKind::OpenAIChat => parse_chat_completions_text(&text),
        ProviderKind::Anthropic => parse_messages_text(&text),
    };
    parsed.ok_or_else(|| {
        format!(
            "标题接口返回中没有文本：{}",
            truncate(&text, MODELS_ERROR_CHARS)
        )
    })
}

// ---------- 聊天 ----------

/// 按时间顺序的已存消息 `(角色, 内容, 状态)` 组装多轮历史，并追加本次用户输入。
///
/// 只保留“用户消息 + 紧随其后的成功助手回复”成对的轮次；失败 / 中断 / 没有回复的轮次整体跳过。
/// 结果以 user 开头、user/assistant 严格交替、以 user 结尾，满足两种协议的约束。
pub fn build_history(stored: &[(Role, &str, Status)], next_user: &str) -> Vec<(Role, String)> {
    build_history_with_limit(stored, next_user, None)
}

/// 组装多轮历史并支持 `history_limit`（仅保留最近 `history_limit` 对有效问答）。
pub fn build_history_with_limit(
    stored: &[(Role, &str, Status)],
    next_user: &str,
    history_limit: Option<u32>,
) -> Vec<(Role, String)> {
    let mut pairs = Vec::new();
    let mut i = 0;
    while i < stored.len() {
        if let (Some((Role::User, q, _)), Some((Role::Assistant, a, Status::Success))) =
            (stored.get(i), stored.get(i + 1))
        {
            pairs.push((
                (Role::User, q.to_string()),
                (Role::Assistant, a.to_string()),
            ));
            i += 2;
        } else {
            i += 1;
        }
    }
    if let Some(limit) = history_limit {
        let limit = limit as usize;
        if pairs.len() > limit {
            let start = pairs.len() - limit;
            pairs = pairs.split_off(start);
        }
    }
    let mut out = Vec::with_capacity(pairs.len() * 2 + 1);
    for (u, a) in pairs {
        out.push(u);
        out.push(a);
    }
    out.push((Role::User, next_user.to_string()));
    out
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChatAttachmentRef {
    pub kind: AttachmentKind,
    pub filename: String,
    pub mime_type: String,
    pub local_path: PathBuf,
    pub size_bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChatTurn {
    pub role: Role,
    pub text: String,
    pub attachments: Vec<ChatAttachmentRef>,
}

pub fn build_multimodal_history(
    stored: &[ChatMessage],
    next_user_text: &str,
    next_attachments: &[NewAttachment],
    history_limit: Option<u32>,
) -> Vec<ChatTurn> {
    let mut pairs = Vec::new();
    let mut i = 0;
    while i < stored.len() {
        if let (Some(u), Some(a)) = (stored.get(i), stored.get(i + 1))
            && u.role == Role::User
            && a.role == Role::Assistant
            && a.reply_to == Some(u.id)
            && a.status == Status::Success
        {
            let u_refs = u
                .attachments
                .iter()
                .map(|att| ChatAttachmentRef {
                    kind: att.kind,
                    filename: att.filename.clone(),
                    mime_type: att.mime_type.clone(),
                    local_path: PathBuf::from(&att.local_path),
                    size_bytes: att.size_bytes,
                })
                .collect();
            pairs.push((
                ChatTurn {
                    role: Role::User,
                    text: u.content.clone(),
                    attachments: u_refs,
                },
                ChatTurn {
                    role: Role::Assistant,
                    text: a.content.clone(),
                    attachments: Vec::new(),
                },
            ));
            i += 2;
        } else {
            i += 1;
        }
    }

    if let Some(limit) = history_limit {
        let limit = limit as usize;
        if pairs.len() > limit {
            let start = pairs.len() - limit;
            pairs = pairs.split_off(start);
        }
    }

    let mut out = Vec::with_capacity(pairs.len() * 2 + 1);
    for (u, a) in pairs {
        out.push(u);
        out.push(a);
    }
    let next_refs = next_attachments
        .iter()
        .map(|att| ChatAttachmentRef {
            kind: att.kind,
            filename: att.filename.clone(),
            mime_type: att.mime_type.clone(),
            local_path: PathBuf::from(&att.local_path),
            size_bytes: att.size_bytes,
        })
        .collect();
    out.push(ChatTurn {
        role: Role::User,
        text: next_user_text.to_string(),
        attachments: next_refs,
    });
    out
}

pub fn chat_body_multimodal(
    kind: ProviderKind,
    model: &str,
    system: &str,
    history: &[ChatTurn],
    params: &ChatParams,
) -> Result<(Value, Value), String> {
    let system = system.trim();

    // 预处理每一轮：文本附件直接追加到正文
    struct ProcessedTurn {
        role: Role,
        wire_text: String,
        redacted_text: String,
        binary_attachments: Vec<(ChatAttachmentRef, String)>, // (att, b64)
    }

    let mut processed: Vec<ProcessedTurn> = Vec::with_capacity(history.len());

    for turn in history {
        let mut wire_text = turn.text.clone();
        let mut redacted_text = extract::redact_data_uris(&turn.text).into_owned();
        let mut binary_attachments = Vec::new();

        for att in &turn.attachments {
            match att.kind {
                AttachmentKind::Text => {
                    let content = std::fs::read_to_string(&att.local_path).map_err(|e| {
                        format!("无法读取文本附件 {}：{e}", att.local_path.display())
                    })?;
                    wire_text.push_str(&format!("\n\n--- 附件: {} ---\n{}", att.filename, content));
                    // 先脱敏再截断，防止内联图片占满预览或留下不完整的数据前缀。
                    let content = extract::redact_data_uris(&content);
                    let preview = if let Some((end, _)) = content.char_indices().nth(2000) {
                        format!("{}...\n(剩余文本已截断)", &content[..end])
                    } else {
                        content.into_owned()
                    };
                    redacted_text
                        .push_str(&format!("\n\n--- 附件: {} ---\n{}", att.filename, preview));
                }
                AttachmentKind::Image | AttachmentKind::Pdf => {
                    let bytes = std::fs::read(&att.local_path).map_err(|e| {
                        format!("无法读取附件文件 {}：{e}", att.local_path.display())
                    })?;
                    let b64 = storage::encode_base64(&bytes);
                    binary_attachments.push((att.clone(), b64));
                }
            }
        }

        processed.push(ProcessedTurn {
            role: turn.role,
            wire_text,
            redacted_text,
            binary_attachments,
        });
    }

    match kind {
        ProviderKind::OpenAI => {
            let mut wire_input = Vec::new();
            let mut redacted_input = Vec::new();

            for turn in processed {
                match turn.role {
                    Role::User => {
                        let mut wire_content = Vec::new();
                        let mut redacted_content = Vec::new();

                        if !turn.wire_text.is_empty() {
                            wire_content.push(json!({
                                "type": "input_text",
                                "text": turn.wire_text,
                            }));
                        }
                        if !turn.redacted_text.is_empty() {
                            redacted_content.push(json!({
                                "type": "input_text",
                                "text": turn.redacted_text,
                            }));
                        }

                        for (att, b64) in turn.binary_attachments {
                            match att.kind {
                                AttachmentKind::Image => {
                                    wire_content.push(json!({
                                        "type": "input_image",
                                        "image_url": format!("data:{};base64,{}", att.mime_type, b64),
                                    }));
                                    redacted_content.push(json!({
                                        "type": "input_image",
                                        "image_url": format!("<image: {} ({} bytes)>", att.filename, att.size_bytes),
                                    }));
                                }
                                AttachmentKind::Pdf => {
                                    wire_content.push(json!({
                                        "type": "input_file",
                                        "filename": att.filename,
                                        "file_data": format!("data:application/pdf;base64,{b64}"),
                                    }));
                                    redacted_content.push(json!({
                                        "type": "input_file",
                                        "filename": att.filename,
                                        "file_data": format!("<pdf: {} ({} bytes)>", att.filename, att.size_bytes),
                                    }));
                                }
                                AttachmentKind::Text => {}
                            }
                        }

                        wire_input.push(json!({ "role": "user", "content": wire_content }));
                        redacted_input.push(json!({ "role": "user", "content": redacted_content }));
                    }
                    Role::Assistant => {
                        wire_input.push(json!({
                            "role": "assistant",
                            "content": [{ "type": "output_text", "text": turn.wire_text }],
                        }));
                        redacted_input.push(json!({
                            "role": "assistant",
                            "content": [{ "type": "output_text", "text": turn.redacted_text }],
                        }));
                    }
                }
            }

            let mut wire_body = json!({ "model": model, "input": wire_input, "stream": true });
            let mut redacted_body =
                json!({ "model": model, "input": redacted_input, "stream": true });

            if !system.is_empty() {
                wire_body["instructions"] = json!(system);
                redacted_body["instructions"] = json!(extract::redact_data_uris(system));
            }
            if let Some(t) = params.temperature {
                wire_body["temperature"] = json!(t);
                redacted_body["temperature"] = json!(t);
            }
            if let Some(m) = params.max_tokens {
                wire_body["max_output_tokens"] = json!(m);
                redacted_body["max_output_tokens"] = json!(m);
            }
            if let Some(ref r) = params.reasoning_effort {
                wire_body["reasoning"] = json!({ "effort": r });
                redacted_body["reasoning"] = json!({ "effort": r });
            }

            Ok((wire_body, redacted_body))
        }
        ProviderKind::OpenAIChat => {
            let mut wire_messages = Vec::new();
            let mut redacted_messages = Vec::new();

            if !system.is_empty() {
                wire_messages.push(json!({ "role": "system", "content": system }));
                redacted_messages.push(
                    json!({ "role": "system", "content": extract::redact_data_uris(system) }),
                );
            }

            for turn in processed {
                let role_str = if turn.role == Role::User {
                    "user"
                } else {
                    "assistant"
                };

                if turn.role == Role::Assistant || turn.binary_attachments.is_empty() {
                    wire_messages.push(json!({
                        "role": role_str,
                        "content": turn.wire_text,
                    }));
                    redacted_messages.push(json!({
                        "role": role_str,
                        "content": turn.redacted_text,
                    }));
                } else {
                    let mut wire_content = Vec::new();
                    let mut redacted_content = Vec::new();

                    if !turn.wire_text.is_empty() {
                        wire_content.push(json!({
                            "type": "text",
                            "text": turn.wire_text,
                        }));
                    }
                    if !turn.redacted_text.is_empty() {
                        redacted_content.push(json!({
                            "type": "text",
                            "text": turn.redacted_text,
                        }));
                    }

                    for (att, b64) in turn.binary_attachments {
                        match att.kind {
                            AttachmentKind::Image => {
                                wire_content.push(json!({
                                    "type": "image_url",
                                    "image_url": {
                                        "url": format!("data:{};base64,{}", att.mime_type, b64),
                                    },
                                }));
                                redacted_content.push(json!({
                                    "type": "image_url",
                                    "image_url": {
                                        "url": format!("<image: {} ({} bytes)>", att.filename, att.size_bytes),
                                    },
                                }));
                            }
                            AttachmentKind::Pdf => {
                                wire_content.push(json!({
                                    "type": "file",
                                    "file": {
                                        "filename": att.filename,
                                        "file_data": format!("data:application/pdf;base64,{b64}"),
                                    },
                                }));
                                redacted_content.push(json!({
                                    "type": "file",
                                    "file": {
                                        "filename": att.filename,
                                        "file_data": format!("<pdf: {} ({} bytes)>", att.filename, att.size_bytes),
                                    },
                                }));
                            }
                            AttachmentKind::Text => {}
                        }
                    }

                    wire_messages.push(json!({
                        "role": role_str,
                        "content": wire_content,
                    }));
                    redacted_messages.push(json!({
                        "role": role_str,
                        "content": redacted_content,
                    }));
                }
            }

            let mut wire_body = json!({
                "model": model,
                "messages": wire_messages,
                "stream": true,
                "stream_options": { "include_usage": true },
            });
            let mut redacted_body = json!({
                "model": model,
                "messages": redacted_messages,
                "stream": true,
                "stream_options": { "include_usage": true },
            });

            if let Some(t) = params.temperature {
                wire_body["temperature"] = json!(t);
                redacted_body["temperature"] = json!(t);
            }
            if let Some(m) = params.max_tokens {
                wire_body["max_tokens"] = json!(m);
                redacted_body["max_tokens"] = json!(m);
            }
            if let Some(ref r) = params.reasoning_effort {
                wire_body["reasoning_effort"] = json!(r);
                redacted_body["reasoning_effort"] = json!(r);
            }

            Ok((wire_body, redacted_body))
        }
        ProviderKind::Anthropic => {
            let mut wire_messages = Vec::new();
            let mut redacted_messages = Vec::new();

            for turn in processed {
                let role_str = if turn.role == Role::User {
                    "user"
                } else {
                    "assistant"
                };

                let mut wire_content = Vec::new();
                let mut redacted_content = Vec::new();

                if !turn.wire_text.is_empty() {
                    wire_content.push(json!({
                        "type": "text",
                        "text": turn.wire_text,
                    }));
                }
                if !turn.redacted_text.is_empty() {
                    redacted_content.push(json!({
                        "type": "text",
                        "text": turn.redacted_text,
                    }));
                }

                for (att, b64) in turn.binary_attachments {
                    match att.kind {
                        AttachmentKind::Image => {
                            wire_content.push(json!({
                                "type": "image",
                                "source": {
                                    "type": "base64",
                                    "media_type": att.mime_type,
                                    "data": b64,
                                },
                            }));
                            redacted_content.push(json!({
                                "type": "image",
                                "source": {
                                    "type": "base64",
                                    "media_type": att.mime_type,
                                    "data": format!("<image: {} ({} bytes)>", att.filename, att.size_bytes),
                                },
                            }));
                        }
                        AttachmentKind::Pdf => {
                            wire_content.push(json!({
                                "type": "document",
                                "source": {
                                    "type": "base64",
                                    "media_type": "application/pdf",
                                    "data": b64,
                                },
                            }));
                            redacted_content.push(json!({
                                "type": "document",
                                "source": {
                                    "type": "base64",
                                    "media_type": "application/pdf",
                                    "data": format!("<pdf: {} ({} bytes)>", att.filename, att.size_bytes),
                                },
                            }));
                        }
                        AttachmentKind::Text => {}
                    }
                }

                wire_messages.push(json!({
                    "role": role_str,
                    "content": wire_content,
                }));
                redacted_messages.push(json!({
                    "role": role_str,
                    "content": redacted_content,
                }));
            }

            let has_thinking = params.reasoning_effort.is_some();
            let budget = match params.reasoning_effort.as_deref() {
                Some("low") => 2048,
                Some("medium") => 4096,
                Some("high") => 8192,
                _ => 0,
            };
            let max_tokens = if has_thinking {
                params
                    .max_tokens
                    .unwrap_or(ANTHROPIC_MAX_TOKENS)
                    .max(budget + 1024)
            } else {
                params.max_tokens.unwrap_or(ANTHROPIC_MAX_TOKENS)
            };

            let mut wire_body = json!({
                "model": model,
                "max_tokens": max_tokens,
                "messages": wire_messages,
                "stream": true
            });
            let mut redacted_body = json!({
                "model": model,
                "max_tokens": max_tokens,
                "messages": redacted_messages,
                "stream": true
            });

            if !system.is_empty() {
                wire_body["system"] = json!(system);
                redacted_body["system"] = json!(extract::redact_data_uris(system));
            }
            if has_thinking {
                wire_body["thinking"] = json!({
                    "type": "enabled",
                    "budget_tokens": budget,
                });
                redacted_body["thinking"] = json!({
                    "type": "enabled",
                    "budget_tokens": budget,
                });
            } else if let Some(t) = params.temperature {
                wire_body["temperature"] = json!(t);
                redacted_body["temperature"] = json!(t);
            }

            Ok((wire_body, redacted_body))
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct ChatParams {
    pub temperature: Option<f64>,
    pub max_tokens: Option<u32>,
    pub reasoning_effort: Option<String>,
}

/// 构造流式对话请求体。系统提示词为空时不出现 `instructions` / `system` 字段。
pub fn chat_body(
    kind: ProviderKind,
    model: &str,
    system: &str,
    history: &[(Role, String)],
) -> Value {
    chat_body_with_params(kind, model, system, history, &ChatParams::default())
}

pub fn chat_body_with_params(
    kind: ProviderKind,
    model: &str,
    system: &str,
    history: &[(Role, String)],
    params: &ChatParams,
) -> Value {
    let system = system.trim();
    match kind {
        ProviderKind::OpenAI => {
            let input: Vec<Value> = history
                .iter()
                .map(|(role, text)| match role {
                    Role::User => json!({ "role": "user", "content": [{ "type": "input_text", "text": text }] }),
                    Role::Assistant => {
                        json!({ "role": "assistant", "content": [{ "type": "output_text", "text": text }] })
                    }
                })
                .collect();
            let mut body = json!({ "model": model, "input": input, "stream": true });
            if !system.is_empty() {
                body["instructions"] = json!(system);
            }
            if let Some(t) = params.temperature {
                body["temperature"] = json!(t);
            }
            if let Some(m) = params.max_tokens {
                body["max_output_tokens"] = json!(m);
            }
            if let Some(ref r) = params.reasoning_effort {
                body["reasoning"] = json!({ "effort": r });
            }
            body
        }
        ProviderKind::OpenAIChat => {
            let mut messages: Vec<Value> = Vec::new();
            if !system.is_empty() {
                messages.push(json!({ "role": "system", "content": system }));
            }
            for (role, text) in history {
                let r = if *role == Role::User {
                    "user"
                } else {
                    "assistant"
                };
                messages.push(json!({ "role": r, "content": text }));
            }
            let mut body = json!({
                "model": model,
                "messages": messages,
                "stream": true,
                "stream_options": { "include_usage": true },
            });
            if let Some(t) = params.temperature {
                body["temperature"] = json!(t);
            }
            if let Some(m) = params.max_tokens {
                body["max_tokens"] = json!(m);
            }
            if let Some(ref r) = params.reasoning_effort {
                body["reasoning_effort"] = json!(r);
            }
            body
        }
        ProviderKind::Anthropic => {
            let messages: Vec<Value> = history
                .iter()
                .map(|(role, text)| {
                    let role = if *role == Role::User {
                        "user"
                    } else {
                        "assistant"
                    };
                    json!({ "role": role, "content": [{ "type": "text", "text": text }] })
                })
                .collect();
            let has_thinking = params.reasoning_effort.is_some();
            let budget = match params.reasoning_effort.as_deref() {
                Some("low") => 2048,
                Some("medium") => 4096,
                Some("high") => 8192,
                _ => 0,
            };
            let max_tokens = if has_thinking {
                params
                    .max_tokens
                    .unwrap_or(ANTHROPIC_MAX_TOKENS)
                    .max(budget + 1024)
            } else {
                params.max_tokens.unwrap_or(ANTHROPIC_MAX_TOKENS)
            };
            let mut body = json!({
                "model": model,
                "max_tokens": max_tokens,
                "messages": messages,
                "stream": true
            });
            if !system.is_empty() {
                body["system"] = json!(system);
            }
            if has_thinking {
                body["thinking"] = json!({
                    "type": "enabled",
                    "budget_tokens": budget,
                });
            } else if let Some(t) = params.temperature {
                body["temperature"] = json!(t);
            }
            body
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ChatOutcome {
    pub http_status: Option<u16>,
    /// 已收到的全部正文（失败时为部分文本）。
    pub text: String,
    /// 已收到的推理/思考过程文本。
    pub thinking: String,
    pub input_tokens: Option<u64>,
    pub output_tokens: Option<u64>,
    pub cancelled: bool,
    pub error: Option<String>,
}

/// SSE 事件中的错误描述：优先 `error.message`，其次 `response.error.message`。
fn event_error(ev: &Value) -> String {
    ev.pointer("/error/message")
        .or_else(|| ev.pointer("/response/error/message"))
        .and_then(Value::as_str)
        .map(String::from)
        .unwrap_or_else(|| truncate(&ev.to_string(), ERROR_BODY_CHARS))
}

/// 处理一条 SSE `data` 负载；返回 `Some(Ok(()))` 表示流结束，`Some(Err)` 表示上游报错。
fn handle_event(
    kind: ProviderKind,
    data: &str,
    out: &mut ChatOutcome,
    on_delta: &mut dyn FnMut(&str),
    on_thinking: &mut dyn FnMut(&str),
) -> Option<Result<(), String>> {
    let ev: Value = serde_json::from_str(data).ok()?;
    match kind {
        ProviderKind::OpenAI => {
            let ty = ev.get("type").and_then(Value::as_str).unwrap_or("");
            match ty {
                "response.output_text.delta" => {
                    if let Some(d) = ev.get("delta").and_then(Value::as_str) {
                        out.text.push_str(d);
                        on_delta(d);
                    }
                }
                "response.reasoning_summary_text.delta" | "response.reasoning_text.delta" => {
                    if let Some(d) = ev.get("delta").and_then(Value::as_str) {
                        out.thinking.push_str(d);
                        on_thinking(d);
                    }
                }
                "response.completed" => {
                    if let Some(usage) = ev.pointer("/response/usage") {
                        if let Some(it) = usage.get("input_tokens").and_then(Value::as_u64) {
                            out.input_tokens = Some(it);
                        }
                        if let Some(ot) = usage.get("output_tokens").and_then(Value::as_u64) {
                            out.output_tokens = Some(ot);
                        }
                    }
                    return Some(Ok(()));
                }
                "error" | "response.failed" => {
                    return Some(Err(event_error(&ev)));
                }
                _ => {}
            }
        }
        ProviderKind::OpenAIChat => {
            if ev.get("error").is_some() {
                return Some(Err(event_error(&ev)));
            }
            if let Some(usage) = ev.get("usage") {
                if let Some(pt) = usage.get("prompt_tokens").and_then(Value::as_u64) {
                    out.input_tokens = Some(pt);
                }
                if let Some(ct) = usage.get("completion_tokens").and_then(Value::as_u64) {
                    out.output_tokens = Some(ct);
                }
            }
            if let Some(choices) = ev.get("choices").and_then(Value::as_array)
                && let Some(first) = choices.first()
                && let Some(delta) = first.get("delta")
            {
                if let Some(content) = delta.get("content").and_then(Value::as_str) {
                    out.text.push_str(content);
                    on_delta(content);
                }
                let reasoning = delta
                    .get("reasoning_content")
                    .or_else(|| delta.get("reasoning"))
                    .and_then(Value::as_str);
                if let Some(r) = reasoning {
                    out.thinking.push_str(r);
                    on_thinking(r);
                }
            }
        }
        ProviderKind::Anthropic => {
            let ty = ev.get("type").and_then(Value::as_str).unwrap_or("");
            match ty {
                "message_start" => {
                    if let Some(it) = ev
                        .pointer("/message/usage/input_tokens")
                        .and_then(Value::as_u64)
                    {
                        out.input_tokens = Some(it);
                    }
                }
                "content_block_delta" => {
                    let delta_type = ev.pointer("/delta/type").and_then(Value::as_str);
                    if delta_type == Some("text_delta") {
                        if let Some(d) = ev.pointer("/delta/text").and_then(Value::as_str) {
                            out.text.push_str(d);
                            on_delta(d);
                        }
                    } else if delta_type == Some("thinking_delta")
                        && let Some(d) = ev.pointer("/delta/thinking").and_then(Value::as_str)
                    {
                        out.thinking.push_str(d);
                        on_thinking(d);
                    }
                }
                "message_delta" => {
                    if let Some(ot) = ev.pointer("/usage/output_tokens").and_then(Value::as_u64) {
                        out.output_tokens = Some(ot);
                    }
                }
                "message_stop" => {
                    return Some(Ok(()));
                }
                "error" => {
                    return Some(Err(event_error(&ev)));
                }
                _ => {}
            }
        }
    }
    None
}

/// 发送流式对话请求，逐段回调增量文本；任何失败都体现在返回值中，不 panic、不吞错。
/// 网关忽略 `stream` 返回普通 JSON 时按非流式解析。
pub fn stream_chat(
    kind: ProviderKind,
    base: &str,
    key: &str,
    body: &Value,
    on_delta: &mut dyn FnMut(&str),
) -> ChatOutcome {
    let cancel = AtomicBool::new(false);
    stream_chat_with_control(kind, base, key, body, &cancel, on_delta, &mut |_| {})
}

/// 发送流式对话请求并支持取消与思考增量回调。
pub fn stream_chat_with_control(
    kind: ProviderKind,
    base: &str,
    key: &str,
    body: &Value,
    cancel: &AtomicBool,
    on_delta: &mut dyn FnMut(&str),
    on_thinking: &mut dyn FnMut(&str),
) -> ChatOutcome {
    let mut out = ChatOutcome::default();
    if cancel.load(Ordering::Relaxed) {
        out.cancelled = true;
        return out;
    }
    let http = match client(CHAT_TIMEOUT_SECS) {
        Ok(c) => c,
        Err(err) => {
            out.error = Some(err);
            return out;
        }
    };
    let path = match kind {
        ProviderKind::OpenAI => "/responses",
        ProviderKind::OpenAIChat => "/chat/completions",
        ProviderKind::Anthropic => "/messages",
    };
    let req = http
        .post(join_url(base, path))
        .header("accept", "text/event-stream")
        .json(body);
    let resp = match authorize(req, kind, key).send() {
        Ok(r) => r,
        Err(err) => {
            out.error = Some(net_error(&err, CHAT_TIMEOUT_SECS));
            return out;
        }
    };
    let status = resp.status().as_u16();
    out.http_status = Some(status);
    let is_sse = resp
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|ct| ct.starts_with("text/event-stream"));
    if !(200..300).contains(&status) || !is_sse {
        let text = match resp.text() {
            Ok(t) => t,
            Err(err) => {
                out.error = Some(format!("读取响应失败：{err}"));
                return out;
            }
        };
        if !(200..300).contains(&status) {
            out.error = Some(format!(
                "HTTP {status}: {}",
                truncate(&text, ERROR_BODY_CHARS)
            ));
            return out;
        }
        struct NonStreamParsed {
            text: String,
            thinking: Option<String>,
            input_tokens: Option<u64>,
            output_tokens: Option<u64>,
        }
        let parsed: Option<NonStreamParsed> = match kind {
            ProviderKind::OpenAI => parse_responses_text(&text).map(|t| NonStreamParsed {
                text: t,
                thinking: None,
                input_tokens: None,
                output_tokens: None,
            }),
            ProviderKind::OpenAIChat => {
                let json: Option<Value> = serde_json::from_str(&text).ok();
                let content = json
                    .as_ref()
                    .and_then(|j| j.pointer("/choices/0/message/content"))
                    .and_then(Value::as_str)
                    .map(|s| s.to_string());
                let reasoning = json
                    .as_ref()
                    .and_then(|j| {
                        j.pointer("/choices/0/message/reasoning_content")
                            .or_else(|| j.pointer("/choices/0/message/reasoning"))
                    })
                    .and_then(Value::as_str)
                    .map(|s| s.to_string());
                let input_tokens = json
                    .as_ref()
                    .and_then(|j| j.pointer("/usage/prompt_tokens"))
                    .and_then(Value::as_u64);
                let output_tokens = json
                    .as_ref()
                    .and_then(|j| j.pointer("/usage/completion_tokens"))
                    .and_then(Value::as_u64);
                content
                    .or_else(|| reasoning.clone())
                    .map(|t| NonStreamParsed {
                        text: t,
                        thinking: reasoning,
                        input_tokens,
                        output_tokens,
                    })
            }
            ProviderKind::Anthropic => parse_messages_text(&text).map(|t| NonStreamParsed {
                text: t,
                thinking: None,
                input_tokens: None,
                output_tokens: None,
            }),
        };
        match parsed {
            Some(NonStreamParsed {
                text: t,
                thinking: r,
                input_tokens: it,
                output_tokens: ot,
            }) => {
                on_delta(&t);
                out.text = t;
                if let Some(r) = r {
                    on_thinking(&r);
                    out.thinking = r;
                }
                out.input_tokens = it;
                out.output_tokens = ot;
            }
            None => {
                out.error = Some(format!(
                    "返回中没有文本：{}",
                    truncate(&text, ERROR_BODY_CHARS)
                ))
            }
        }
        return out;
    }

    let mut finished = false;
    let mut data = String::new();
    for line in BufReader::new(resp).lines() {
        if cancel.load(Ordering::Relaxed) {
            out.cancelled = true;
            out.error = None;
            return out;
        }
        let line = match line {
            Ok(l) => l,
            Err(err) => {
                out.error = Some(format!("读取流失败：{err}"));
                return out;
            }
        };
        if let Some(d) = line.strip_prefix("data:") {
            if !data.is_empty() {
                data.push('\n');
            }
            data.push_str(d.trim_start());
            continue;
        }
        if !line.is_empty() {
            continue;
        }
        // 空行：一个事件结束
        let payload = std::mem::take(&mut data);
        if payload.is_empty() {
            continue;
        }
        if payload == "[DONE]" {
            finished = true;
            continue;
        }
        match handle_event(kind, &payload, &mut out, on_delta, on_thinking) {
            Some(Ok(())) => finished = true,
            Some(Err(err)) => {
                out.error = Some(err);
                return out;
            }
            None => {}
        }
    }
    if cancel.load(Ordering::Relaxed) {
        out.cancelled = true;
        out.error = None;
        return out;
    }
    if !data.is_empty() {
        if data == "[DONE]" {
            finished = true;
        } else if let Some(r) = handle_event(kind, &data, &mut out, on_delta, on_thinking) {
            match r {
                Ok(()) => finished = true,
                Err(err) => {
                    out.error = Some(err);
                    return out;
                }
            }
        }
    }
    if out.text.is_empty() && out.thinking.is_empty() {
        out.error = Some(if finished {
            "返回中没有文本".into()
        } else {
            "连接提前结束，没有收到回复".into()
        });
    } else if !finished {
        out.error = Some("连接提前结束，回复可能不完整".into());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn m5_redact_data_uris_without_changing_wire_or_surrounding_text() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("box.json");
        let payload = "YWJjZGVm".repeat(320);
        let receipt = format!(r#"{{"箱规":{{"图":"data:image/png;base64,{payload}","数量":8}}}}"#);
        std::fs::write(&path, &receipt).unwrap();
        let history = [
            ChatTurn {
                role: Role::User,
                text: "需补货 24 件。".into(),
                attachments: vec![],
            },
            ChatTurn {
                role: Role::Assistant,
                text: "图例 ![箱](data:image/webp;base64,Ym94) 已登记。".into(),
                attachments: vec![],
            },
            ChatTurn {
                role: Role::User,
                text: "根据箱规计算整箱数。".into(),
                attachments: vec![ChatAttachmentRef {
                    kind: AttachmentKind::Text,
                    filename: "box.json".into(),
                    mime_type: "text/plain".into(),
                    local_path: path,
                    size_bytes: receipt.len() as u64,
                }],
            },
        ];
        for kind in ProviderKind::ALL {
            let (wire, snapshot) = chat_body_multimodal(
                kind,
                "inventory",
                "参考资料：DATA:application/pdf;charset=UTF-8;BASE64,cGRm",
                &history,
                &ChatParams::default(),
            )
            .unwrap();
            let snapshot = snapshot.to_string();
            for encoded in ["Ym94", "cGRm", "YWJjZGVm"] {
                assert!(wire.to_string().contains(encoded));
                assert!(!snapshot.contains(encoded), "{kind:?}");
            }
            assert!(snapshot.contains("已登记") && snapshot.contains("数量"));
            assert_eq!(snapshot.matches("[内联数据已省略]").count(), 3);
        }
    }
}
