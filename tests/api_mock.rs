mod common;

use base64::Engine;
use common::{MockServer, Reply, tiny_png};
use imageclient::api::{self, GenerateRequest};
use imageclient::db::{ProviderKind, Role, Status};

const KEY: &str = "sk-test-SECRET-123";

fn req() -> GenerateRequest {
    GenerateRequest {
        model: "gpt-image-x".into(),
        prompt: "一只猫".into(),
        size: "1024x1024".into(),
        n: 1,
    }
}

fn b64_png() -> String {
    base64::engine::general_purpose::STANDARD.encode(tiny_png())
}

// AC-003, BN-003
#[test]
fn list_models_parses_ids_and_sends_bearer() {
    let srv = MockServer::start(vec![(
        "/v1/models",
        Reply::json(200, r#"{"data":[{"id":"gpt-image-1"},{"id":"gpt-4o"}]}"#),
    )]);
    let models = api::list_models(ProviderKind::OpenAI, &format!("{}/v1/", srv.base), KEY).unwrap();
    assert_eq!(models, vec!["gpt-image-1", "gpt-4o"]);
    let r = &srv.recorded()[0];
    assert_eq!(r.method, "GET");
    assert_eq!(r.path, "/v1/models");
    assert_eq!(
        r.authorization.as_deref(),
        Some(format!("Bearer {KEY}").as_str())
    );
}

// AC-009, BN-001
#[test]
fn list_models_error_shows_status_without_key() {
    let srv = MockServer::start(vec![(
        "/models",
        Reply::json(401, r#"{"error":"bad key"}"#),
    )]);
    let err = api::list_models(ProviderKind::OpenAI, &srv.base, KEY).unwrap_err();
    assert!(err.contains("401"), "{err}");
    assert!(err.contains("bad key"), "{err}");
    assert!(!err.contains(KEY));
}

// AC-006, AC-007, AC-013, Q-4
#[test]
fn generation_b64_saved_and_body_redacted() {
    let b64 = b64_png();
    let srv = MockServer::start(vec![(
        "/v1/images/generations",
        Reply::json(
            200,
            &format!(r#"{{"created":1,"data":[{{"b64_json":"{b64}"}}]}}"#),
        ),
    )]);
    let dir = tempfile::tempdir().unwrap();
    let out = api::generate_images(&format!("{}/v1", srv.base), KEY, &req(), dir.path());

    let r = &srv.recorded()[0];
    assert_eq!(r.method, "POST");
    assert_eq!(r.path, "/v1/images/generations");
    let sent: serde_json::Value = serde_json::from_str(&r.body).unwrap();
    assert_eq!(sent["model"], "gpt-image-x");
    assert_eq!(sent["prompt"], "一只猫");
    assert_eq!(sent["n"], 1);
    assert_eq!(sent["size"], "1024x1024");
    assert_eq!(sent["response_format"], "b64_json");

    assert_eq!(out.http_status, Some(200));
    assert!(out.error.is_none(), "{:?}", out.error);
    assert_eq!(out.images.len(), 1);
    let img = &out.images[0];
    assert!(img.path.starts_with(dir.path()));
    assert_eq!(img.path.extension().unwrap(), "png");
    assert_eq!(std::fs::read(&img.path).unwrap(), tiny_png());
    assert_eq!((img.width, img.height), (Some(2), Some(3)));
    assert_eq!(img.source_field, "b64_json");

    let body = out.response_body.unwrap();
    assert!(
        !body.contains(&b64),
        "base64 must be replaced in stored body"
    );
    assert!(body.contains("\"created\""));
    assert!(body.contains(&img.path.display().to_string()));
}

// AC-007: url 与 response_url 下载
#[test]
fn generation_downloads_url_and_response_url() {
    let png = tiny_png();
    let files = MockServer::start(vec![
        ("/files/a.png", Reply::bytes("image/png", png.clone())),
        (
            "/files/b",
            Reply::bytes("application/octet-stream", png.clone()),
        ),
    ]);
    let body = format!(
        r#"{{"data":[{{"url":"{0}/files/a.png"}},{{"response_url":"{0}/files/b"}}]}}"#,
        files.base
    );
    let gw = MockServer::start(vec![("/images/generations", Reply::json(200, &body))]);
    let dir = tempfile::tempdir().unwrap();
    let out = api::generate_images(&gw.base, KEY, &req(), dir.path());
    assert_eq!(out.images.len(), 2, "{:?}", out);
    assert_eq!(out.images[0].source_field, "url");
    assert_eq!(
        out.images[0].origin.as_deref(),
        Some(format!("{}/files/a.png", files.base).as_str())
    );
    assert_eq!(out.images[1].source_field, "response_url");
    assert_ne!(
        out.images[0].path, out.images[1].path,
        "BN-002: no overwrite"
    );
    for img in &out.images {
        assert_eq!(std::fs::read(&img.path).unwrap(), png);
    }
    assert_eq!(out.response_body.as_deref(), Some(body.as_str()));
}

#[test]
fn generation_response_url_only() {
    let png = tiny_png();
    let files = MockServer::start(vec![(
        "/r/1",
        Reply::bytes("application/octet-stream", png.clone()),
    )]);
    let gw = MockServer::start(vec![(
        "/images/generations",
        Reply::json(
            200,
            &format!(r#"{{"data":[{{"response_url":"{}/r/1"}}]}}"#, files.base),
        ),
    )]);
    let dir = tempfile::tempdir().unwrap();
    let out = api::generate_images(&gw.base, KEY, &req(), dir.path());
    assert_eq!(out.images.len(), 1, "{:?}", out);
    assert_eq!(out.images[0].source_field, "response_url");
}

// AC-019, BN-011: 链接返回 HTML，不能存成图片，失败原因可见，原文保留
#[test]
fn html_link_rejected_and_plaintext_kept() {
    let files = MockServer::start(vec![(
        "/x.png",
        Reply {
            status: 200,
            content_type: "text/html",
            body: b"<!DOCTYPE html><html></html>".to_vec(),
        },
    )]);
    let raw = format!(r#"{{"data":[{{"url":"{}/x.png"}}]}}"#, files.base);
    let gw = MockServer::start(vec![("/images/generations", Reply::json(200, &raw))]);
    let dir = tempfile::tempdir().unwrap();
    let out = api::generate_images(&gw.base, KEY, &req(), dir.path());
    assert!(out.images.is_empty());
    assert_eq!(
        std::fs::read_dir(dir.path()).unwrap().count(),
        0,
        "no file written"
    );
    assert_eq!(out.failures.len(), 1);
    assert!(out.failures[0].contains("不是图片"), "{:?}", out.failures);
    assert_eq!(out.response_body.as_deref(), Some(raw.as_str()));
}

// AC-019: 无任何候选
#[test]
fn no_candidates_returns_plaintext() {
    let gw = MockServer::start(vec![(
        "/images/generations",
        Reply::json(200, r#"{"result":"ok"}"#),
    )]);
    let dir = tempfile::tempdir().unwrap();
    let out = api::generate_images(&gw.base, KEY, &req(), dir.path());
    assert!(out.images.is_empty());
    assert_eq!(out.response_body.as_deref(), Some(r#"{"result":"ok"}"#));
    assert!(
        out.error.as_deref().unwrap_or("").contains("没有"),
        "{:?}",
        out.error
    );
}

// 部分成功
#[test]
fn partial_success_lists_failures() {
    let png = tiny_png();
    let files = MockServer::start(vec![("/ok.png", Reply::bytes("image/png", png))]);
    let raw = format!(
        r#"{{"data":[{{"url":"{0}/ok.png"}},{{"url":"{0}/missing.png"}}]}}"#,
        files.base
    );
    let gw = MockServer::start(vec![("/images/generations", Reply::json(200, &raw))]);
    let dir = tempfile::tempdir().unwrap();
    let out = api::generate_images(&gw.base, KEY, &req(), dir.path());
    assert_eq!(out.images.len(), 1);
    assert_eq!(out.failures.len(), 1);
    assert!(out.failures[0].contains("404"), "{:?}", out.failures);
}

// AC-009, BN-001: 非 2xx
#[test]
fn http_error_kept_without_key() {
    let gw = MockServer::start(vec![(
        "/images/generations",
        Reply {
            status: 502,
            content_type: "text/html",
            body: b"<!DOCTYPE html>bad gateway".to_vec(),
        },
    )]);
    let dir = tempfile::tempdir().unwrap();
    let out = api::generate_images(&gw.base, KEY, &req(), dir.path());
    assert_eq!(out.http_status, Some(502));
    assert!(out.images.is_empty());
    let err = out.error.unwrap();
    assert!(err.contains("HTTP 502"), "{err}");
    assert!(!err.contains(KEY));
    assert_eq!(
        out.response_body.as_deref(),
        Some("<!DOCTYPE html>bad gateway")
    );
}

// 网络错误不得含 Key
#[test]
fn network_error_without_key() {
    let dir = tempfile::tempdir().unwrap();
    let out = api::generate_images("http://127.0.0.1:1", KEY, &req(), dir.path());
    let err = out.error.unwrap();
    assert!(!err.is_empty());
    assert!(!err.contains(KEY));
    assert!(out.http_status.is_none());
}

// AC-016
#[test]
fn title_via_responses_output_array() {
    let gw = MockServer::start(vec![(
        "/v1/responses",
        Reply::json(
            200,
            r#"{"output":[{"type":"reasoning"},{"type":"message","content":[{"type":"output_text","text":"橘猫晒太阳"}]}]}"#,
        ),
    )]);
    let t = api::generate_title(
        ProviderKind::OpenAI,
        &format!("{}/v1/", gw.base),
        KEY,
        "gpt-4o-mini",
        "输入文本",
    )
    .unwrap();
    assert_eq!(t, "橘猫晒太阳");
    let r = &gw.recorded()[0];
    assert_eq!(r.path, "/v1/responses");
    let sent: serde_json::Value = serde_json::from_str(&r.body).unwrap();
    assert_eq!(sent["model"], "gpt-4o-mini");
    assert_eq!(sent["input"], "输入文本");
    assert_eq!(
        r.authorization.as_deref(),
        Some(format!("Bearer {KEY}").as_str())
    );
}

#[test]
fn title_prefers_output_text_and_reports_errors() {
    assert_eq!(
        api::parse_responses_text(r#"{"output_text":"标题A","output":[]}"#).as_deref(),
        Some("标题A")
    );
    assert_eq!(api::parse_responses_text(r#"{"output":[]}"#), None);

    let gw = MockServer::start(vec![(
        "/responses",
        Reply::json(500, r#"{"error":"boom"}"#),
    )]);
    let err = api::generate_title(ProviderKind::OpenAI, &gw.base, KEY, "m", "x").unwrap_err();
    assert!(err.contains("500") && !err.contains(KEY), "{err}");
}

// ---------- assistant-chat ----------

fn hist(pairs: &[(Role, &str)]) -> Vec<(Role, String)> {
    pairs.iter().map(|(r, t)| (*r, t.to_string())).collect()
}

// assistant-chat AC-003
#[test]
fn anthropic_models_uses_api_key_headers() {
    let srv = MockServer::start(vec![(
        "/v1/models",
        Reply::json(
            200,
            r#"{"data":[{"id":"claude-sonnet-4-5","type":"model"}],"has_more":false}"#,
        ),
    )]);
    let models =
        api::list_models(ProviderKind::Anthropic, &format!("{}/v1", srv.base), KEY).unwrap();
    assert_eq!(models, vec!["claude-sonnet-4-5"]);
    let r = &srv.recorded()[0];
    assert_eq!(r.headers.get("x-api-key").map(String::as_str), Some(KEY));
    assert_eq!(
        r.headers.get("anthropic-version").map(String::as_str),
        Some(api::ANTHROPIC_VERSION)
    );
    assert!(r.authorization.is_none(), "Claude 不发送 Bearer");
}

// assistant-chat AC-007, BN-002
#[test]
fn anthropic_chat_headers_body_and_stream() {
    let srv = MockServer::start(vec![(
        "/v1/messages",
        Reply::sse(&[
            (
                "message_start",
                r#"{"type":"message_start","message":{"id":"m1","role":"assistant","content":[]}}"#,
            ),
            (
                "content_block_start",
                r#"{"type":"content_block_start","index":0,"content_block":{"type":"text","text":""}}"#,
            ),
            ("ping", r#"{"type":"ping"}"#),
            (
                "content_block_delta",
                r#"{"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"你"}}"#,
            ),
            (
                "content_block_delta",
                r#"{"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"好"}}"#,
            ),
            (
                "content_block_stop",
                r#"{"type":"content_block_stop","index":0}"#,
            ),
            ("message_stop", r#"{"type":"message_stop"}"#),
        ]),
    )]);
    let h = hist(&[
        (Role::User, "hi"),
        (Role::Assistant, "hello"),
        (Role::User, "再说一遍"),
    ]);
    let body = api::chat_body(ProviderKind::Anthropic, "claude-x", "你是助手", &h);
    let mut deltas = Vec::new();
    let out = api::stream_chat(
        ProviderKind::Anthropic,
        &format!("{}/v1", srv.base),
        KEY,
        &body,
        &mut |d| deltas.push(d.to_string()),
    );
    assert_eq!(out.error, None);
    assert_eq!(out.http_status, Some(200));
    assert_eq!(out.text, "你好");
    assert_eq!(deltas, vec!["你", "好"]);

    let r = &srv.recorded()[0];
    assert_eq!(r.path, "/v1/messages");
    assert_eq!(r.headers.get("x-api-key").map(String::as_str), Some(KEY));
    assert_eq!(
        r.headers.get("anthropic-version").map(String::as_str),
        Some(api::ANTHROPIC_VERSION)
    );
    let sent: serde_json::Value = serde_json::from_str(&r.body).unwrap();
    assert_eq!(sent["model"], "claude-x");
    assert_eq!(sent["system"], "你是助手");
    assert_eq!(sent["stream"], true);
    assert_eq!(sent["max_tokens"], api::ANTHROPIC_MAX_TOKENS);
    assert_eq!(
        sent["messages"],
        serde_json::json!([
            {"role":"user","content":[{"type":"text","text":"hi"}]},
            {"role":"assistant","content":[{"type":"text","text":"hello"}]},
            {"role":"user","content":[{"type":"text","text":"再说一遍"}]}
        ])
    );
    // BN-002：空系统提示词不出现 system 字段
    let empty = api::chat_body(ProviderKind::Anthropic, "claude-x", "  ", &h);
    assert!(empty.get("system").is_none());
}

// assistant-chat AC-006, AC-009, BN-002
#[test]
fn responses_chat_body_and_stream() {
    let srv = MockServer::start(vec![(
        "/responses",
        Reply::sse(&[
            (
                "response.created",
                r#"{"type":"response.created","response":{"id":"r1"}}"#,
            ),
            (
                "response.output_text.delta",
                r#"{"type":"response.output_text.delta","delta":"Hel"}"#,
            ),
            (
                "response.output_text.delta",
                r#"{"type":"response.output_text.delta","delta":"lo"}"#,
            ),
            (
                "response.output_text.done",
                r#"{"type":"response.output_text.done","text":"Hello"}"#,
            ),
            (
                "response.completed",
                r#"{"type":"response.completed","response":{"id":"r1"}}"#,
            ),
        ]),
    )]);
    let h = hist(&[(Role::User, "a"), (Role::Assistant, "b"), (Role::User, "c")]);
    let body = api::chat_body(ProviderKind::OpenAI, "gpt-x", "sys", &h);
    let out = api::stream_chat(ProviderKind::OpenAI, &srv.base, KEY, &body, &mut |_| {});
    assert_eq!((out.error, out.text.as_str()), (None, "Hello"));

    let r = &srv.recorded()[0];
    assert_eq!(
        r.authorization.as_deref(),
        Some(format!("Bearer {KEY}").as_str())
    );
    let sent: serde_json::Value = serde_json::from_str(&r.body).unwrap();
    assert_eq!(sent["model"], "gpt-x");
    assert_eq!(sent["instructions"], "sys");
    assert_eq!(sent["stream"], true);
    assert_eq!(
        sent["input"],
        serde_json::json!([
            {"role":"user","content":[{"type":"input_text","text":"a"}]},
            {"role":"assistant","content":[{"type":"output_text","text":"b"}]},
            {"role":"user","content":[{"type":"input_text","text":"c"}]}
        ])
    );
    assert!(
        api::chat_body(ProviderKind::OpenAI, "gpt-x", "", &h)
            .get("instructions")
            .is_none()
    );
    // BN-004：请求体不含 Key
    assert!(!r.body.contains(KEY));
}

// assistant-chat BN-006：流中 error 事件与 HTTP 错误都记为失败，保留已收到的文本，错误不含 Key
#[test]
fn chat_errors_are_reported() {
    let srv = MockServer::start(vec![
        (
            "/a/messages",
            Reply::sse(&[
                (
                    "content_block_delta",
                    r#"{"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"部分"}}"#,
                ),
                (
                    "error",
                    r#"{"type":"error","error":{"type":"overloaded_error","message":"Overloaded"}}"#,
                ),
            ]),
        ),
        (
            "/b/responses",
            Reply::json(401, r#"{"error":{"message":"bad key"}}"#),
        ),
        (
            "/c/responses",
            Reply::sse(&[(
                "response.failed",
                r#"{"type":"response.failed","response":{"error":{"code":"server_error","message":"boom"}}}"#,
            )]),
        ),
    ]);
    let h = hist(&[(Role::User, "x")]);
    let a = api::stream_chat(
        ProviderKind::Anthropic,
        &format!("{}/a", srv.base),
        KEY,
        &api::chat_body(ProviderKind::Anthropic, "m", "", &h),
        &mut |_| {},
    );
    assert_eq!(a.text, "部分");
    assert!(
        a.error.as_deref().unwrap().contains("Overloaded"),
        "{:?}",
        a.error
    );

    let b = api::stream_chat(
        ProviderKind::OpenAI,
        &format!("{}/b", srv.base),
        KEY,
        &api::chat_body(ProviderKind::OpenAI, "m", "", &h),
        &mut |_| {},
    );
    assert_eq!(b.http_status, Some(401));
    let err = b.error.unwrap();
    assert!(
        err.contains("401") && err.contains("bad key") && !err.contains(KEY),
        "{err}"
    );

    let c = api::stream_chat(
        ProviderKind::OpenAI,
        &format!("{}/c", srv.base),
        KEY,
        &api::chat_body(ProviderKind::OpenAI, "m", "", &h),
        &mut |_| {},
    );
    assert!(
        c.error.as_deref().unwrap().contains("boom"),
        "{:?}",
        c.error
    );

    let net = api::stream_chat(
        ProviderKind::OpenAI,
        "http://127.0.0.1:1",
        KEY,
        &api::chat_body(ProviderKind::OpenAI, "m", "", &h),
        &mut |_| {},
    );
    assert!(net.error.is_some() && !net.error.unwrap().contains(KEY));
}

// assistant-chat：网关忽略 stream 返回普通 JSON 时仍能取到文本
#[test]
fn chat_non_stream_fallback() {
    let srv = MockServer::start(vec![
        (
            "/a/messages",
            Reply::json(
                200,
                r#"{"content":[{"type":"text","text":"整段"}],"stop_reason":"end_turn"}"#,
            ),
        ),
        (
            "/o/responses",
            Reply::json(
                200,
                r#"{"output":[{"type":"message","content":[{"type":"output_text","text":"整段O"}]}]}"#,
            ),
        ),
    ]);
    let h = hist(&[(Role::User, "x")]);
    let a = api::stream_chat(
        ProviderKind::Anthropic,
        &format!("{}/a", srv.base),
        KEY,
        &api::chat_body(ProviderKind::Anthropic, "m", "", &h),
        &mut |_| {},
    );
    assert_eq!((a.error, a.text.as_str()), (None, "整段"));
    let o = api::stream_chat(
        ProviderKind::OpenAI,
        &format!("{}/o", srv.base),
        KEY,
        &api::chat_body(ProviderKind::OpenAI, "m", "", &h),
        &mut |_| {},
    );
    assert_eq!((o.error, o.text.as_str()), (None, "整段O"));
}

// assistant-chat AC-013
#[test]
fn title_uses_messages_for_anthropic() {
    let gw = MockServer::start(vec![(
        "/messages",
        Reply::json(200, r#"{"content":[{"type":"text","text":"晒太阳的猫"}]}"#),
    )]);
    let t =
        api::generate_title(ProviderKind::Anthropic, &gw.base, KEY, "claude-x", "输入").unwrap();
    assert_eq!(t, "晒太阳的猫");
    let r = &gw.recorded()[0];
    assert_eq!(r.headers.get("x-api-key").map(String::as_str), Some(KEY));
    let sent: serde_json::Value = serde_json::from_str(&r.body).unwrap();
    assert_eq!(
        sent["messages"],
        serde_json::json!([{"role":"user","content":[{"type":"text","text":"输入"}]}])
    );
    assert!(sent["max_tokens"].is_number());
}

// assistant-chat AC-008, BN-003
#[test]
fn history_alternates_and_skips_failed() {
    use Role::*;
    use Status::*;
    let stored = [
        (User, "q1", Success),
        (Assistant, "a1", Success),
        (User, "q2", Success),
        (Assistant, "部分", Error), // 失败轮次整体跳过
        (User, "q3", Success),
        (Assistant, "", Interrupted),
        (User, "q4", Success),
        (Assistant, "a4", Success),
        (User, "孤立", Success), // 没有回复的用户消息跳过
    ];
    let h = api::build_history(&stored, "q5");
    assert_eq!(
        h,
        hist(&[
            (User, "q1"),
            (Assistant, "a1"),
            (User, "q4"),
            (Assistant, "a4"),
            (User, "q5")
        ])
    );
    assert_eq!(api::build_history(&[], "only"), hist(&[(User, "only")]));
    for w in h.windows(2) {
        assert_ne!(w[0].0, w[1].0, "角色必须交替");
    }
}

// multimodal-chat-and-image-edit M1: Chat Params, OpenAI Chat Completions, Thinking, Abort, History Limit
#[test]
fn history_limit_respects_n_pairs_and_never_includes_thinking() {
    use Role::*;
    use Status::*;
    let stored = [
        (User, "q1", Success),
        (Assistant, "a1", Success),
        (User, "q2", Success),
        (Assistant, "a2", Success),
        (User, "q3", Success),
        (Assistant, "a3", Success),
    ];
    let h1 = api::build_history_with_limit(&stored, "q4", Some(2));
    assert_eq!(
        h1,
        hist(&[
            (User, "q2"),
            (Assistant, "a2"),
            (User, "q3"),
            (Assistant, "a3"),
            (User, "q4")
        ])
    );
    let h2 = api::build_history_with_limit(&stored, "q4", Some(1));
    assert_eq!(h2, hist(&[(User, "q3"), (Assistant, "a3"), (User, "q4")]));
    let h_none = api::build_history_with_limit(&stored, "q4", None);
    assert_eq!(h_none.len(), 7);
}

#[test]
fn openai_chat_completions_body_and_params() {
    let h = hist(&[
        (Role::User, "hi"),
        (Role::Assistant, "hello"),
        (Role::User, "what's up"),
    ]);
    let params = api::ChatParams {
        temperature: Some(0.7),
        max_tokens: Some(2048),
        reasoning_effort: Some("high".into()),
    };
    let body = api::chat_body_with_params(
        ProviderKind::OpenAIChat,
        "gpt-4o",
        "system-msg",
        &h,
        &params,
    );
    assert_eq!(body["model"], "gpt-4o");
    assert_eq!(body["stream"], true);
    assert_eq!(body["stream_options"]["include_usage"], true);
    assert_eq!(body["temperature"], 0.7);
    assert_eq!(body["max_tokens"], 2048);
    assert_eq!(body["reasoning_effort"], "high");
    assert_eq!(body["messages"][0]["role"], "system");
    assert_eq!(body["messages"][0]["content"], "system-msg");
    assert_eq!(body["messages"][1]["role"], "user");
    assert_eq!(body["messages"][1]["content"], "hi");
    assert_eq!(body["messages"][2]["role"], "assistant");
    assert_eq!(body["messages"][2]["content"], "hello");
    assert_eq!(body["messages"][3]["role"], "user");
    assert_eq!(body["messages"][3]["content"], "what's up");
}

#[test]
fn openai_chat_streaming_thinking_usage_and_abort() {
    let srv = MockServer::start(vec![(
        "/chat/completions",
        Reply::sse(&[
            (
                "delta",
                r#"{"choices":[{"delta":{"reasoning_content":"think1"}}]}"#,
            ),
            ("delta", r#"{"choices":[{"delta":{"content":"ans1"}}]}"#),
            (
                "delta",
                r#"{"choices":[{"delta":{"reasoning_content":"think2"}}]}"#,
            ),
            ("delta", r#"{"choices":[{"delta":{"content":"ans2"}}]}"#),
            (
                "usage",
                r#"{"usage":{"prompt_tokens":15,"completion_tokens":35}}"#,
            ),
            ("done", "[DONE]"),
        ]),
    )]);

    let h = hist(&[(Role::User, "q")]);
    let body = api::chat_body(ProviderKind::OpenAIChat, "gpt-4o", "", &h);
    let mut deltas = Vec::new();
    let mut thinkings = Vec::new();
    let cancel = std::sync::atomic::AtomicBool::new(false);
    let outcome = api::stream_chat_with_control(
        ProviderKind::OpenAIChat,
        &srv.base,
        KEY,
        &body,
        &cancel,
        &mut |d| deltas.push(d.to_string()),
        &mut |t| thinkings.push(t.to_string()),
    );

    assert_eq!(outcome.text, "ans1ans2");
    assert_eq!(outcome.thinking, "think1think2");
    assert_eq!(deltas, vec!["ans1", "ans2"]);
    assert_eq!(thinkings, vec!["think1", "think2"]);
    assert_eq!(outcome.input_tokens, Some(15));
    assert_eq!(outcome.output_tokens, Some(35));
    assert!(!outcome.cancelled);
    assert!(outcome.error.is_none());
}

#[test]
fn openai_chat_streaming_abort_mid_stream() {
    let srv = MockServer::start(vec![(
        "/chat/completions",
        Reply::sse(&[
            ("delta", r#"{"choices":[{"delta":{"content":"chunk1"}}]}"#),
            ("delta", r#"{"choices":[{"delta":{"content":"chunk2"}}]}"#),
            ("delta", r#"{"choices":[{"delta":{"content":"chunk3"}}]}"#),
            ("done", "[DONE]"),
        ]),
    )]);

    let h = hist(&[(Role::User, "q")]);
    let body = api::chat_body(ProviderKind::OpenAIChat, "gpt-4o", "", &h);
    let cancel = std::sync::atomic::AtomicBool::new(false);
    let outcome = api::stream_chat_with_control(
        ProviderKind::OpenAIChat,
        &srv.base,
        KEY,
        &body,
        &cancel,
        &mut |_| {
            cancel.store(true, std::sync::atomic::Ordering::Relaxed);
        },
        &mut |_| {},
    );

    assert!(outcome.cancelled);
    assert_eq!(outcome.text, "chunk1");
    assert!(outcome.error.is_none());
}

#[test]
fn openai_chat_title_generation() {
    let gw = MockServer::start(vec![(
        "/chat/completions",
        Reply::json(
            200,
            r#"{"choices":[{"message":{"content":"  新的标题  "}}]}"#,
        ),
    )]);
    let t = api::generate_title(ProviderKind::OpenAIChat, &gw.base, KEY, "gpt-4o", "hi").unwrap();
    assert_eq!(t, "  新的标题  ");
    assert_eq!(
        imageclient::title::clean_title(&t).as_deref(),
        Some("新的标题")
    );
    let r = &gw.recorded()[0];
    assert_eq!(
        r.headers.get("authorization").map(String::as_str),
        Some(format!("Bearer {KEY}").as_str())
    );
}

#[test]
fn anthropic_thinking_and_usage() {
    let srv = MockServer::start(vec![(
        "/messages",
        Reply::sse(&[
            (
                "message_start",
                r#"{"type":"message_start","message":{"usage":{"input_tokens":50}}}"#,
            ),
            (
                "content_block_delta",
                r#"{"type":"content_block_delta","delta":{"type":"thinking_delta","thinking":"hmm"}}"#,
            ),
            (
                "content_block_delta",
                r#"{"type":"content_block_delta","delta":{"type":"text_delta","text":"hello"}}"#,
            ),
            (
                "message_delta",
                r#"{"type":"message_delta","usage":{"output_tokens":25}}"#,
            ),
            ("message_stop", r#"{"type":"message_stop"}"#),
        ]),
    )]);

    let h = hist(&[(Role::User, "q")]);
    let body = api::chat_body(ProviderKind::Anthropic, "claude-3-7-sonnet", "", &h);
    let mut think = String::new();
    let outcome = api::stream_chat_with_control(
        ProviderKind::Anthropic,
        &srv.base,
        KEY,
        &body,
        &std::sync::atomic::AtomicBool::new(false),
        &mut |_| {},
        &mut |t| think.push_str(t),
    );

    assert_eq!(outcome.text, "hello");
    assert_eq!(outcome.thinking, "hmm");
    assert_eq!(think, "hmm");
    assert_eq!(outcome.input_tokens, Some(50));
    assert_eq!(outcome.output_tokens, Some(25));
}

#[test]
fn openai_responses_thinking_and_usage() {
    let srv = MockServer::start(vec![(
        "/responses",
        Reply::sse(&[
            (
                "delta",
                r#"{"type":"response.reasoning_text.delta","delta":"deep thought"}"#,
            ),
            (
                "delta",
                r#"{"type":"response.output_text.delta","delta":"answer"}"#,
            ),
            (
                "completed",
                r#"{"type":"response.completed","response":{"usage":{"input_tokens":100,"output_tokens":200}}}"#,
            ),
        ]),
    )]);

    let h = hist(&[(Role::User, "q")]);
    let body = api::chat_body(ProviderKind::OpenAI, "o3-mini", "", &h);
    let outcome = api::stream_chat_with_control(
        ProviderKind::OpenAI,
        &srv.base,
        KEY,
        &body,
        &std::sync::atomic::AtomicBool::new(false),
        &mut |_| {},
        &mut |_| {},
    );

    assert_eq!(outcome.text, "answer");
    assert_eq!(outcome.thinking, "deep thought");
    assert_eq!(outcome.input_tokens, Some(100));
    assert_eq!(outcome.output_tokens, Some(200));
}

#[test]
fn chat_body_multimodal_all_three_protocols_and_redaction() {
    use imageclient::api::{ChatAttachmentRef, ChatParams, ChatTurn};
    use imageclient::storage::{self, AttachmentKind};

    let dir = tempfile::tempdir().unwrap();
    let img = storage::save_attachment_bytes(dir.path(), "pic.png", &tiny_png()).unwrap();
    let pdf =
        storage::save_attachment_bytes(dir.path(), "doc.pdf", b"%PDF-1.4\nhello pdf\n").unwrap();
    let txt = storage::save_attachment_bytes(dir.path(), "note.rs", b"fn main() {}").unwrap();
    let img_b64 = storage::encode_base64(&tiny_png());
    let pdf_b64 = storage::encode_base64(b"%PDF-1.4\nhello pdf\n");

    let turn = ChatTurn {
        role: Role::User,
        text: "请分析这些文件".into(),
        attachments: vec![
            ChatAttachmentRef {
                kind: AttachmentKind::Image,
                filename: img.filename.clone(),
                mime_type: img.mime_type.clone(),
                local_path: img.local_path.clone(),
                size_bytes: img.size_bytes,
            },
            ChatAttachmentRef {
                kind: AttachmentKind::Pdf,
                filename: pdf.filename.clone(),
                mime_type: pdf.mime_type.clone(),
                local_path: pdf.local_path.clone(),
                size_bytes: pdf.size_bytes,
            },
            ChatAttachmentRef {
                kind: AttachmentKind::Text,
                filename: txt.filename.clone(),
                mime_type: txt.mime_type.clone(),
                local_path: txt.local_path.clone(),
                size_bytes: txt.size_bytes,
            },
        ],
    };

    for kind in ProviderKind::ALL {
        let (wire, redacted) = api::chat_body_multimodal(
            kind,
            "multi-model",
            "sys",
            std::slice::from_ref(&turn),
            &ChatParams::default(),
        )
        .unwrap();
        let wire_s = wire.to_string();
        let red_s = redacted.to_string();
        assert!(wire_s.contains(&img_b64), "{kind:?} wire missing img b64");
        assert!(wire_s.contains(&pdf_b64), "{kind:?} wire missing pdf b64");
        assert!(
            wire_s.contains("fn main() {}"),
            "{kind:?} wire missing text attachment"
        );
        assert!(
            !red_s.contains(&img_b64) && !red_s.contains(&pdf_b64),
            "{kind:?} redacted leaked raw base64: {red_s}"
        );
        assert!(
            red_s.contains("<image:") && red_s.contains("<pdf:"),
            "{kind:?} redacted missing placeholders: {red_s}"
        );
        match kind {
            ProviderKind::OpenAI => {
                let parts = wire["input"][0]["content"].as_array().unwrap();
                assert!(parts.iter().any(|p| p["type"] == "input_image"));
                assert!(parts.iter().any(|p| p["type"] == "input_file"));
            }
            ProviderKind::OpenAIChat => {
                let parts = wire["messages"][1]["content"].as_array().unwrap();
                assert!(parts.iter().any(|p| p["type"] == "image_url"));
                assert!(parts.iter().any(|p| p["type"] == "file"));
            }
            ProviderKind::Anthropic => {
                let parts = wire["messages"][0]["content"].as_array().unwrap();
                assert!(parts.iter().any(|p| p["type"] == "image"));
                assert!(parts.iter().any(|p| p["type"] == "document"));
            }
        }
    }
}

#[test]
fn generate_images_with_n_count() {
    let b64 = b64_png();
    let mut png2 = tiny_png();
    png2.extend_from_slice(b"extra2");
    let b64_2 = base64::engine::general_purpose::STANDARD.encode(&png2);
    let mut png3 = tiny_png();
    png3.extend_from_slice(b"extra3");
    let b64_3 = base64::engine::general_purpose::STANDARD.encode(&png3);
    let srv = MockServer::start(vec![(
        "/v1/images/generations",
        Reply::json(
            200,
            &format!(
                r#"{{"created":1,"data":[{{"b64_json":"{b64}"}},{{"b64_json":"{b64_2}"}},{{"b64_json":"{b64_3}"}}]}}"#
            ),
        ),
    )]);
    let dir = tempfile::tempdir().unwrap();
    let mut r = req();
    r.n = 3;
    let out = api::generate_images(&format!("{}/v1", srv.base), KEY, &r, dir.path());

    let recorded = &srv.recorded()[0];
    let sent: serde_json::Value = serde_json::from_str(&recorded.body).unwrap();
    assert_eq!(sent["n"], 3);
    assert_eq!(out.images.len(), 3);
}

#[test]
fn edit_images_multipart_single_and_multiple_with_mask() {
    let b64 = b64_png();
    let mut png2 = tiny_png();
    png2.extend_from_slice(b"extra2");
    let b64_2 = base64::engine::general_purpose::STANDARD.encode(&png2);
    let srv1 = MockServer::start(vec![(
        "/images/edits",
        Reply::json(
            200,
            &format!(r#"{{"created":1,"data":[{{"b64_json":"{b64}"}}]}}"#),
        ),
    )]);
    let srv2 = MockServer::start(vec![(
        "/images/edits",
        Reply::json(
            200,
            &format!(r#"{{"created":2,"data":[{{"b64_json":"{b64}"}},{{"b64_json":"{b64_2}"}}]}}"#),
        ),
    )]);

    let dir = tempfile::tempdir().unwrap();
    let img1_path = dir.path().join("ref1.png");
    let img2_path = dir.path().join("ref2.jpg");
    let mask_path = dir.path().join("mask.png");
    std::fs::write(&img1_path, tiny_png()).unwrap();
    std::fs::write(&img2_path, tiny_png()).unwrap();
    std::fs::write(&mask_path, tiny_png()).unwrap();

    // 1 ref, no mask
    let req1 = api::EditRequest {
        model: "dall-e-2".into(),
        prompt: "make it sunny".into(),
        size: "1024x1024".into(),
        n: 1,
        references: vec![img1_path.clone()],
        mask: None,
    };
    let out1 = api::edit_images(&srv1.base, KEY, &req1, dir.path());
    assert_eq!(out1.images.len(), 1);
    let r1 = &srv1.recorded()[0];
    assert_eq!(r1.method, "POST");
    assert_eq!(r1.path, "/images/edits");
    assert!(
        r1.headers
            .get("content-type")
            .unwrap()
            .contains("multipart/form-data")
    );
    assert!(r1.body.contains("image"));
    assert!(!r1.body.contains("image[]"));
    assert!(!r1.body.contains("mask"));
    assert!(r1.body.contains("model"));
    assert!(r1.body.contains("dall-e-2"));

    // 2 refs + mask
    let req2 = api::EditRequest {
        model: "dall-e-2".into(),
        prompt: "blend with mask".into(),
        size: "512x512".into(),
        n: 2,
        references: vec![img1_path, img2_path],
        mask: Some(mask_path),
    };
    let out2 = api::edit_images(&srv2.base, KEY, &req2, dir.path());
    assert_eq!(out2.images.len(), 2);
    let r2 = &srv2.recorded()[0];
    assert!(r2.body.contains("image[]"));
    assert!(r2.body.contains("mask"));
}

#[test]
fn generate_images_via_chat_responses_and_chat_completions() {
    let b64 = b64_png();
    // 1. OpenAI Responses with image_generation_call output
    let srv_responses = MockServer::start(vec![(
        "/responses",
        Reply::json(
            200,
            &format!(
                r#"{{
                    "output_text": "Here is the image you requested:",
                    "output": [
                        {{
                            "type": "image_generation_call",
                            "result": "{b64}"
                        }}
                    ]
                }}"#
            ),
        ),
    )]);
    let dir = tempfile::tempdir().unwrap();
    let turn = api::ChatTurn {
        role: Role::User,
        text: "draw a cat".into(),
        attachments: Vec::new(),
    };
    let chat_out = api::generate_images_via_chat(
        ProviderKind::OpenAI,
        &srv_responses.base,
        KEY,
        "chatgpt-4o",
        std::slice::from_ref(&turn),
        dir.path(),
    );
    assert_eq!(chat_out.outcome.images.len(), 1);
    assert_eq!(
        chat_out.assistant_text.as_deref(),
        Some("Here is the image you requested:")
    );
    let r = &srv_responses.recorded()[0];
    let sent: serde_json::Value = serde_json::from_str(&r.body).unwrap();
    assert_eq!(sent["stream"], false);

    // 2. OpenAI Chat Completions with markdown data URI in message content + prose
    let srv_chat = MockServer::start(vec![(
        "/chat/completions",
        Reply::json(
            200,
            &format!(
                r#"{{"choices":[{{"message":{{"role":"assistant","content":"Certainly! Here is your cute kitten:\n\n![kitten](data:image/png;base64,{b64})\n\nIt is playing with a ball of yarn."}}}}]}}"#
            ),
        ),
    )]);
    let chat_out2 = api::generate_images_via_chat(
        ProviderKind::OpenAIChat,
        &srv_chat.base,
        KEY,
        "gpt-4o",
        &[turn],
        dir.path(),
    );
    assert_eq!(chat_out2.outcome.images.len(), 1);
    assert_eq!(
        chat_out2.assistant_text.as_deref(),
        Some(
            "Certainly! Here is your cute kitten:

It is playing with a ball of yarn."
        )
    );
}

fn start_seq_server(
    responses: Vec<(u16, String)>,
) -> (String, std::sync::Arc<std::sync::Mutex<Vec<String>>>) {
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::{Arc, Mutex};

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let bodies = Arc::new(Mutex::new(Vec::new()));
    let captured = bodies.clone();
    std::thread::spawn(move || {
        for (status, reply_body) in responses {
            let Ok((mut stream, _)) = listener.accept() else {
                break;
            };
            let mut raw = Vec::new();
            let mut buf = [0u8; 4096];
            let header_end = loop {
                let n = stream.read(&mut buf).unwrap_or(0);
                if n == 0 {
                    break raw.len();
                }
                raw.extend_from_slice(&buf[..n]);
                if let Some(pos) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
                    break pos + 4;
                }
            };
            let header_str = String::from_utf8_lossy(&raw[..header_end]).to_string();
            let content_len: usize = header_str
                .lines()
                .find_map(|l| {
                    let (k, v) = l.split_once(':')?;
                    k.eq_ignore_ascii_case("content-length")
                        .then(|| v.trim().parse().ok())
                        .flatten()
                })
                .unwrap_or(0);
            while raw.len() < header_end + content_len {
                let n = stream.read(&mut buf).unwrap_or(0);
                if n == 0 {
                    break;
                }
                raw.extend_from_slice(&buf[..n]);
            }
            let body_str = String::from_utf8_lossy(&raw[header_end..]).to_string();
            captured.lock().unwrap().push(body_str);
            let resp = format!(
                "HTTP/1.1 {status} OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply_body}",
                reply_body.len()
            );
            let _ = stream.write_all(resp.as_bytes());
            let _ = stream.flush();
        }
    });
    (base, bodies)
}

#[test]
fn image_endpoints_retry_without_response_format_on_400() {
    let b64 = b64_png();
    let ok_json = format!(r#"{{"data":[{{"b64_json":"{b64}"}}]}}"#);
    let err_400 = r#"{"error":{"message":"Unknown parameter: 'response_format'."}}"#.to_string();
    let dir = tempfile::tempdir().unwrap();

    // 1. /images/generations retries cleanly without response_format
    let (gen_base, gen_bodies) =
        start_seq_server(vec![(400, err_400.clone()), (200, ok_json.clone())]);
    let out = api::generate_images(&gen_base, KEY, &req(), dir.path());
    assert_eq!(out.images.len(), 1);
    assert!(out.error.is_none());
    let recorded = gen_bodies.lock().unwrap();
    assert_eq!(recorded.len(), 2);
    assert!(recorded[0].contains("response_format"));
    assert!(!recorded[1].contains("response_format"));

    // 2. /images/edits retries cleanly without response_format
    let ref_path = dir.path().join("ref.png");
    std::fs::write(&ref_path, tiny_png()).unwrap();
    let (edit_base, edit_bodies) = start_seq_server(vec![(400, err_400), (200, ok_json)]);
    let edit_out = api::edit_images(
        &edit_base,
        KEY,
        &api::EditRequest {
            model: "gpt-image-1".into(),
            prompt: "make brighter".into(),
            size: "1024x1024".into(),
            n: 1,
            references: vec![ref_path],
            mask: None,
        },
        dir.path(),
    );
    assert_eq!(edit_out.images.len(), 1);
    assert!(edit_out.error.is_none());
    let edit_rec = edit_bodies.lock().unwrap();
    assert_eq!(edit_rec.len(), 2);
    assert!(edit_rec[0].contains("response_format"));
    assert!(!edit_rec[1].contains("response_format"));
}

#[test]
fn chat_image_mode_sends_tools_and_modalities_with_fallback() {
    let b64 = b64_png();
    let dir = tempfile::tempdir().unwrap();
    let turn = api::ChatTurn {
        role: Role::User,
        text: "draw a mountain".into(),
        attachments: Vec::new(),
    };

    // 1. OpenAI Responses includes tools: [{"type": "image_generation"}]
    let srv_resp = MockServer::start(vec![(
        "/responses",
        Reply::json(
            200,
            &format!(r#"{{"output":[{{"type":"image_generation_call","result":"{b64}"}}]}}"#),
        ),
    )]);
    let out = api::generate_images_via_chat(
        ProviderKind::OpenAI,
        &srv_resp.base,
        KEY,
        "gpt-4o",
        std::slice::from_ref(&turn),
        dir.path(),
    );
    assert_eq!(out.outcome.images.len(), 1);
    let sent: serde_json::Value = serde_json::from_str(&srv_resp.recorded()[0].body).unwrap();
    assert_eq!(sent["tools"][0]["type"], "image_generation");

    // 2. OpenAI Chat Completions sends modalities and falls back on 400 rejecting modalities
    let ok_chat = format!(
        r#"{{"choices":[{{"message":{{"content":"![img](data:image/png;base64,{b64})"}}}}]}}"#
    );
    let (chat_base, chat_bodies) = start_seq_server(vec![
        (
            400,
            r#"{"error":{"message":"Unrecognized field: modalities"}}"#.into(),
        ),
        (200, ok_chat),
    ]);
    let out2 = api::generate_images_via_chat(
        ProviderKind::OpenAIChat,
        &chat_base,
        KEY,
        "gemini-2.5-flash-image",
        &[turn],
        dir.path(),
    );
    assert_eq!(out2.outcome.images.len(), 1);
    let rec = chat_bodies.lock().unwrap();
    assert_eq!(rec.len(), 2);
    assert!(rec[0].contains("modalities"));
    assert!(!rec[1].contains("modalities"));
}

// multimodal-chat-and-image-edit AC-008 / BN-006
#[test]
fn m5_chat_retry_missing_attachment_never_calls_provider() {
    use imageclient::{
        core::{AppCore, NoopNotifier},
        db::{Db, NewAttachment},
        storage::AttachmentKind,
    };
    let srv = MockServer::start(vec![]);
    let dir = tempfile::tempdir().unwrap();
    let (db, _) = Db::open(&dir.path().join("orders.db")).unwrap();
    let pid = db
        .add_provider("库存分析", &srv.base, KEY, ProviderKind::OpenAI)
        .unwrap();
    db.set_provider_models(pid, &["text".into()]).unwrap();
    let cid = db.create_conversation(1).unwrap().id;
    let att = NewAttachment {
        kind: AttachmentKind::Text,
        filename: "库存.csv".into(),
        mime_type: "text/plain".into(),
        local_path: dir.path().join("库存.csv").display().to_string(),
        size_bytes: 48,
        width: None,
        height: None,
    };
    let uid = db
        .add_chat_user_with_attachments(cid, "按附件计算安全库存", pid, "text", "{}", &[att])
        .unwrap();
    let aid = db.add_chat_pending(cid).unwrap();
    db.finish_chat(
        aid,
        Status::Success,
        "日均出库12件，安全期2天，需24件。",
        Some(200),
        None,
    )
    .unwrap();
    let saved = db.list_chat_messages(cid).unwrap();
    let mut app = AppCore::new(db, None, std::sync::Arc::new(NoopNotifier));
    app.retry_chat_user(uid);
    assert!(!app.is_chatting());
    assert_eq!(app.db.list_chat_messages(cid).unwrap(), saved);
    assert!(app.banner.is_some());
    assert!(srv.recorded().is_empty());
}

#[test]
fn m5_retry_count_edit_prompt_validates_original_n_before_sending() {
    use imageclient::{
        core::{AppCore, NoopNotifier},
        db::{Db, SentRequest},
    };
    let cases = [
        (r#"{"n":3}"#, 3),
        (r#"{"n":4}"#, 4),
        ("{}", 1),
        ("not-json", 1),
        (r#"{"n":0}"#, 1),
        (r#"{"n":5}"#, 1),
        (r#"{"n":"3"}"#, 1),
        (r#"{"n":1.5}"#, 1),
    ];
    let server = MockServer::start(
        cases
            .iter()
            .map(|_| {
                (
                    "/images/generations",
                    Reply::json(503, r#"{"error":"offline"}"#),
                )
            })
            .collect(),
    );
    let dir = tempfile::tempdir().unwrap();
    let (db, _) = Db::open(&dir.path().join("labels.db")).unwrap();
    let pid = db
        .add_provider("仓储标识", &server.base, KEY, ProviderKind::OpenAI)
        .unwrap();
    db.set_provider_models(pid, &["labels".into()]).unwrap();
    let mut app = AppCore::new(db, None, std::sync::Arc::new(NoopNotifier));
    for (i, (raw, n)) in cases.into_iter().enumerate() {
        let t = app.db.create_topic().unwrap();
        let uid = app
            .db
            .add_user_message(
                t.id,
                "蓝色仓储标志",
                &SentRequest {
                    provider_id: pid,
                    model_id: "labels".into(),
                    size: "1024x1024".into(),
                    request_json: raw.into(),
                },
            )
            .unwrap();
        app.reload_topics();
        app.select_topic(Some(t.id));
        app.set_image_count(2);
        app.edit_and_retry_image(uid, "绿色冷藏区标志".into());
        let start = std::time::Instant::now();
        while app.is_generating() {
            assert!(start.elapsed().as_secs() < 5);
            std::thread::sleep(std::time::Duration::from_millis(5));
            app.poll_jobs();
        }
        let wire: serde_json::Value = serde_json::from_str(&server.recorded()[i].body).unwrap();
        assert_eq!(wire["n"], n, "{raw}");
        assert_eq!(wire["prompt"], "绿色冷藏区标志");
        assert_eq!(
            app.db.list_messages(t.id).unwrap()[0]
                .request_json
                .as_deref(),
            Some(raw)
        );
    }
}
