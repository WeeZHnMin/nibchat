//! 风控 / 限流的识别与上报。
//!
//! 服务端用 `STREAM_ERROR` 下发判定，其中 `extra.decision` 是二次编码的 JSON 字符串。
//! 两个要点：`error_code` 的文案（rate limited）与真判定（`type: verify`）不是一回事；
//! 这类轮次没有 `SSE_ACK`（远端会话未建立），所以验证后重发是安全的。

use std::sync::Mutex;

use serde::Serialize;
use serde_json::Value;
use tauri::{AppHandle, Emitter, Manager};

/// 服务端的风控决策对象（`extra.decision` 解出来的那层）。
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RiskDecision {
    pub code: String,
    pub from: String,
    pub kind: String,
    pub subtype: String,
    pub scene: String,
    pub log_id: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RiskKind {
    Verify,
    RateLimited,
    LoginExpired,
    Unknown,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RiskEvent {
    pub kind: RiskKind,
    pub error_code: Option<i64>,
    pub error_msg: String,
    pub message: String,
    /// 现在立刻重发有没有意义。`Verify` 必须先去验证；`RateLimited` 冷却后可以。
    pub retryable: bool,
    pub decision: Option<RiskDecision>,
}

impl RiskEvent {
    /// 带 log_id 的完整文案，直接进错误气泡。
    pub fn detail(&self) -> String {
        match &self.decision {
            Some(decision) if !decision.log_id.is_empty() => {
                format!("{}（log_id {}）", self.message, decision.log_id)
            }
            Some(decision) if !decision.kind.is_empty() => {
                format!("{}（decision: {}）", self.message, decision.kind)
            }
            _ => self.message.clone(),
        }
    }
}

/// 解析 `extra` 里的 `decision`（可能是字符串，也可能已经是对象）。
pub fn parse_decision(extra: &Value) -> Option<RiskDecision> {
    let raw = extra.get("decision")?;
    let text = match raw {
        Value::String(text) => text.clone(),
        other => other.to_string(),
    };
    let value: Value = serde_json::from_str(&text).ok()?;
    let field = |key: &str| {
        value
            .get(key)
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string()
    };
    Some(RiskDecision {
        code: field("code"),
        from: field("from"),
        kind: field("type"),
        subtype: field("subtype"),
        scene: field("verify_scene"),
        log_id: field("log_id"),
    })
}

pub fn classify(
    decision: Option<&RiskDecision>,
    error_code: Option<i64>,
    error_msg: &str,
) -> RiskKind {
    if decision.map(|decision| decision.kind == "verify") == Some(true) {
        return RiskKind::Verify;
    }
    if matches!(error_code, Some(-7 | 401 | 403)) {
        return RiskKind::LoginExpired;
    }
    let lowered = error_msg.to_ascii_lowercase();
    if error_code == Some(RATE_LIMITED_CODE) || lowered.contains("rate limit") {
        return RiskKind::RateLimited;
    }
    if lowered.contains("login required")
        || lowered.contains("not logged in")
        || lowered.contains("session expired")
        || error_msg.contains("未登录")
        || error_msg.contains("登录")
    {
        return RiskKind::LoginExpired;
    }
    RiskKind::Unknown
}

pub const RATE_LIMITED_CODE: i64 = 710_022_004;

/// 从 `STREAM_ERROR` 的 data 构造一个风险事件。
pub fn from_stream_error(data: &str) -> RiskEvent {
    let value: Value = serde_json::from_str(data).unwrap_or(Value::Null);
    let error_code = value
        .get("error_code")
        .and_then(Value::as_i64)
        .or_else(|| {
            value
                .get("code")
                .and_then(|code| code.as_i64().or_else(|| code.as_str()?.parse().ok()))
        });
    let error_msg = value
        .get("error_msg")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let decision = value.get("extra").and_then(parse_decision);
    let kind = classify(decision.as_ref(), error_code, &error_msg);
    let (message, retryable) = match kind {
        RiskKind::Verify => ("豆包要求这个账号完成身份验证，这一轮没有发给模型。", false),
        RiskKind::RateLimited => ("豆包判定请求过于频繁，这一轮没有发给模型。", true),
        RiskKind::LoginExpired => ("豆包登录态已失效，请重新登录。", false),
        RiskKind::Unknown => ("豆包返回了一个未识别的错误，这一轮没有发给模型。", true),
    };
    RiskEvent {
        kind,
        error_code,
        error_msg,
        message: message.to_string(),
        retryable,
        decision,
    }
}

/// HTTP 状态码层面的同类判定（429/401/403 走不到 SSE 那一步）。
pub fn from_http_status(status: u16, snippet: &str) -> Option<RiskEvent> {
    let (kind, message, retryable) = match status {
        401 | 403 => (
            RiskKind::LoginExpired,
            "豆包登录态已失效，请重新登录。",
            false,
        ),
        429 => (
            RiskKind::RateLimited,
            "豆包判定请求过于频繁，稍后再试。",
            true,
        ),
        _ => return None,
    };
    Some(RiskEvent {
        kind,
        error_code: None,
        error_msg: format!("HTTP {status} {snippet}").trim().to_string(),
        message: message.to_string(),
        retryable,
        decision: None,
    })
}

/// 全局单槽：一次验证管住账号下所有流（豆包的验证是账号级的，不是会话级的）。
#[derive(Default)]
pub struct RiskState(Mutex<Option<RiskEvent>>);

impl RiskState {
    pub fn get(&self) -> Option<RiskEvent> {
        self.0
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .clone()
    }

    pub fn set(&self, event: Option<RiskEvent>) {
        *self.0.lock().unwrap_or_else(|error| error.into_inner()) = event;
    }
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct RiskPayload {
    stream_id: String,
    #[serde(flatten)]
    risk: RiskEvent,
}

/// 记下状态并推给前端。前端拿到 `chat://risk` 后画阻断卡片。
pub fn record(app: &AppHandle, stream_id: &str, event: RiskEvent) {
    app.state::<RiskState>().set(Some(event.clone()));
    let _ = app.emit(
        "chat://risk",
        RiskPayload {
            stream_id: stream_id.to_string(),
            risk: event,
        },
    );
}

#[tauri::command]
pub fn doubao_risk_state(app: AppHandle) -> Option<RiskEvent> {
    app.state::<RiskState>().get()
}

#[tauri::command]
pub fn doubao_clear_risk(app: AppHandle) {
    app.state::<RiskState>().set(None);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 真机原样报文（2026-11-30 09:55，带附件发送时被抓到的那一帧）。
    const REAL_FRAME: &str = r#"{"error_code":710022004,"error_msg":"rate limited","extra":{"decision":"{\"code\":\"10000\",\"from\":\"shark_admin\",\"version\":\"\",\"type\":\"verify\",\"region\":\"cn\",\"subtype\":\"semantic_reasoning\",\"server_sdk_env\":\"{\\\"idc\\\":\\\"hl\\\"}\",\"log_id\":\"20261130095544F63C59B79DADB7EDD8FD\",\"verify_scene\":\"doubao_message_web\"}","ack":"1"}}"#;

    #[test]
    fn real_frame_is_recognised_as_verify() {
        let event = from_stream_error(REAL_FRAME);
        assert_eq!(event.kind, RiskKind::Verify);
        assert_eq!(event.error_code, Some(RATE_LIMITED_CODE));
        assert!(!event.retryable, "验证没过之前重发只会加重判定");

        let decision = event.decision.expect("应解析出 decision");
        assert_eq!(decision.kind, "verify");
        assert_eq!(decision.from, "shark_admin");
        assert_eq!(decision.subtype, "semantic_reasoning");
        assert_eq!(decision.scene, "doubao_message_web");
        assert_eq!(decision.log_id, "20261130095544F63C59B79DADB7EDD8FD");
    }

    #[test]
    fn detail_carries_log_id() {
        let event = from_stream_error(REAL_FRAME);
        assert!(event.detail().contains("20261130095544F63C59B79DADB7EDD8FD"));
    }

    #[test]
    fn rate_limited_without_decision_is_still_classified() {
        let frame = r#"{"error_code":710022004,"error_msg":"rate limited"}"#;
        let event = from_stream_error(frame);
        assert_eq!(event.kind, RiskKind::RateLimited);
        assert!(event.retryable, "冷却后重发有意义");
        assert!(event.decision.is_none());
    }

    #[test]
    fn unknown_code_falls_back_to_unknown() {
        let frame = r#"{"error_code":123,"error_msg":"boom"}"#;
        let event = from_stream_error(frame);
        assert_eq!(event.kind, RiskKind::Unknown);
    }

    #[test]
    fn login_required_codes_are_not_reported_as_unknown() {
        for frame in [
            r#"{"error_code":-7,"error_msg":"session expired"}"#,
            r#"{"code":"-7","error_msg":"please sign in"}"#,
            r#"{"error_code":403,"error_msg":"forbidden"}"#,
        ] {
            let event = from_stream_error(frame);
            assert_eq!(event.kind, RiskKind::LoginExpired, "{frame}");
            assert!(!event.retryable);
        }
    }

    #[test]
    fn decision_may_already_be_an_object() {
        let frame = r#"{"error_code":1,"error_msg":"x","extra":{"decision":{"type":"verify","log_id":"L1"}}}"#;
        let event = from_stream_error(frame);
        assert_eq!(event.kind, RiskKind::Verify);
        assert_eq!(event.decision.unwrap().log_id, "L1");
    }

    #[test]
    fn http_statuses_map_to_the_same_scale() {
        assert_eq!(
            from_http_status(429, "").unwrap().kind,
            RiskKind::RateLimited
        );
        assert_eq!(
            from_http_status(403, "").unwrap().kind,
            RiskKind::LoginExpired
        );
        assert!(from_http_status(500, "").is_none());
    }

    #[test]
    fn state_is_single_slot() {
        let state = RiskState::default();
        assert!(state.get().is_none());
        state.set(Some(from_stream_error(REAL_FRAME)));
        assert_eq!(state.get().unwrap().kind, RiskKind::Verify);
        state.set(None);
        assert!(state.get().is_none());
    }
}
