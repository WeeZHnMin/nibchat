pub mod body;
pub mod models;
pub mod quota;
pub mod reducer;

use std::time::Duration;

use futures_util::StreamExt;
use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager};

use super::super::chat::ActiveStreams;
use super::client::{Chat, Session};
use super::identity::Identity;
use super::util::{now_ms, now_sec, quote};
use crate::agent::doubao::risk;
use crate::agent::doubao::sse;
use crate::agent::projection;
use crate::app::storage::{RemoteSession, Storage};
use reducer::{WorkBlock, WorkOutcome, WorkReducer};
use serde_json::Value;

const BASE: &str = "https://www.doubao.com";
const PATH: &str = "/chat/completion";
const PROVIDER: &str = "doubao_work";
const IDLE_TIMEOUT: Duration = Duration::from_secs(180);
const TOTAL_TIMEOUT: Duration = Duration::from_secs(1800);

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct WorkBlockPayload {
    stream_id: String,
    block: WorkBlock,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct DonePayload {
    stream_id: String,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct ErrorPayload {
    stream_id: String,
    message: String,
}

fn restore_session(app: &AppHandle, conversation_id: &str, chat: &mut Chat) -> Result<(), String> {
    let Some(saved) = app.state::<Storage>().remote_session(conversation_id)? else {
        return Ok(());
    };
    if saved.provider != PROVIDER || saved.remote_id.is_empty() {
        return Ok(());
    }
    chat.set_session(Session {
        conversation_id: saved.remote_id,
        section_id: saved.section_id,
        last_index: saved.last_index,
        tools_introduced: false,
    });
    Ok(())
}

fn save_session(app: &AppHandle, conversation_id: &str, chat: &Chat) -> Result<(), String> {
    let session = chat.session();
    if session.conversation_id.is_empty() {
        return Ok(());
    }
    app.state::<Storage>().save_remote_session(&RemoteSession {
        conversation_id: conversation_id.to_string(),
        provider: PROVIDER.to_string(),
        remote_id: session.conversation_id.clone(),
        section_id: session.section_id.clone(),
        last_index: session.last_index,
        synced_message_id: None,
        tools_introduced: false,
    })
}

fn last_user_text(app: &AppHandle, conversation_id: &str) -> Result<String, String> {
    let stored = app.state::<Storage>().messages(conversation_id)?;
    let Some(message) = stored.iter().rev().find(|item| item.role == "user") else {
        return Err("会话里没有用户消息".into());
    };
    let unsupported = message
        .parts
        .as_array()
        .map(|parts| {
            parts.iter().any(|part| {
                !matches!(
                    part.get("type").and_then(serde_json::Value::as_str),
                    Some("text") | Some("markdown")
                )
            })
        })
        .unwrap_or(false);
    if unsupported {
        return Err("豆包云电脑目前只支持文字消息，附件和本地文件尚未接入".into());
    }
    let text = projection::message_text(&message.parts);
    if text.trim().is_empty() {
        return Err("消息内容为空".into());
    }
    Ok(text)
}

#[tauri::command]
pub async fn doubao_work_models(app: AppHandle) -> Result<models::WorkModels, String> {
    let identity = Identity::load_from_app(&app)?;
    if !identity.is_logged_in() {
        return Err("尚未登录豆包，请先登录".into());
    }
    let mut chat = Chat::open(identity)?;
    chat.ensure_fresh_token().await;
    models::load(&mut chat, true).await
}

#[tauri::command]
pub async fn doubao_work_quota(app: AppHandle) -> Result<quota::WorkQuota, String> {
    let identity = Identity::load_from_app(&app)?;
    if !identity.is_logged_in() {
        return Err("尚未登录豆包，请先登录".into());
    }
    let mut chat = Chat::open(identity)?;
    quota::fetch(&mut chat).await
}

#[tauri::command]
pub async fn doubao_work_send_chat(
    app: AppHandle,
    conversation_id: String,
    model_key: Option<String>,
    reasoning_effort: Option<i64>,
) -> Result<String, String> {
    let (protocol, _) = app
        .state::<Storage>()
        .conversation_provider(&conversation_id)?
        .ok_or_else(|| "会话不存在".to_string())?;
    if protocol != PROVIDER {
        return Err("这个会话不是豆包云电脑模式，请在模型菜单里切换到「豆包 · 云电脑」".into());
    }
    let text = last_user_text(&app, &conversation_id)?;
    let stream_id = uuid::Uuid::new_v4().to_string();
    app.state::<ActiveStreams>().register(&stream_id)?;
    let handle = app.clone();
    let id = stream_id.clone();
    tauri::async_runtime::spawn(async move {
        let result = run(
            &handle,
            &conversation_id,
            &text,
            &id,
            model_key.as_deref(),
            reasoning_effort,
        )
        .await;
        handle.state::<ActiveStreams>().unregister(&id);
        match result {
            Ok(()) => {
                let _ = handle.emit("chat://done", DonePayload { stream_id: id });
            }
            Err(message) => {
                let _ = handle.emit(
                    "chat://error",
                    ErrorPayload {
                        stream_id: id,
                        message,
                    },
                );
            }
        }
    });
    Ok(stream_id)
}

async fn run(
    app: &AppHandle,
    conversation_id: &str,
    text: &str,
    stream_id: &str,
    model_key: Option<&str>,
    reasoning_effort: Option<i64>,
) -> Result<(), String> {
    let identity = Identity::load_from_app(app)?;
    if !identity.is_logged_in() {
        return Err("尚未登录豆包，请先登录".into());
    }
    let mut chat = Chat::open(identity)?;
    chat.ensure_fresh_token().await;
    restore_session(app, conversation_id, &mut chat)?;
    let catalog = models::load(&mut chat, false).await?;
    let wanted = model_key
        .filter(|key| !key.trim().is_empty())
        .unwrap_or(&catalog.default_key);
    let model = catalog
        .models
        .iter()
        .find(|model| model.key == wanted)
        .ok_or_else(|| "所选豆包云电脑模型不在当前列表里，请重新打开模型菜单选择".to_string())?;
    let effort = reasoning_effort
        .filter(|level| {
            model
                .reasoning_options
                .iter()
                .any(|option| option.level == *level)
        })
        .unwrap_or(model.default_reasoning);

    let delivery_app = app.clone();
    let delivery_id = stream_id.to_string();
    let mut on_block = move |block: &WorkBlock| {
        let _ = delivery_app.emit(
            "chat://work-block",
            WorkBlockPayload {
                stream_id: delivery_id.clone(),
                block: block.clone(),
            },
        );
    };
    let active_app = app.clone();
    let active_id = stream_id.to_string();
    let should_continue = move || active_app.state::<ActiveStreams>().is_active(&active_id);

    let result = stream_once(
        &mut chat,
        text,
        &model.key,
        effort,
        &model.extra_params,
        &should_continue,
        &mut on_block,
    )
    .await;
    if let Err(error) = save_session(app, conversation_id, &chat) {
        eprintln!("[doubao-work] 保存云电脑会话游标失败：{error}");
    }
    result?;
    Ok(())
}

async fn stream_once(
    chat: &mut Chat,
    text: &str,
    model_key: &str,
    reasoning_effort: i64,
    model_extra_params: &Value,
    should_continue: &(dyn Fn() -> bool + Sync),
    on_block: &mut (dyn FnMut(&WorkBlock) + Send),
) -> Result<WorkOutcome, String> {
    let started = now_ms();
    let ids = super::body::TurnIds::fresh();
    let bot_id = chat.identity().bot_id();
    if bot_id.trim().is_empty() {
        return Err("登录态里缺少 bot_id，请重新登录豆包".into());
    }
    let conversation_id = chat.session().conversation_id.clone();
    let section_id = chat.session().section_id.clone();
    let last_index = chat.session().last_index;
    let body = body::build_body(
        &bot_id,
        text,
        &conversation_id,
        &section_id,
        last_index,
        started,
        now_sec(),
        &ids,
        model_key,
        reasoning_effort,
        model_extra_params,
    );
    let token = chat.ms_token_value().to_string();
    let query = chat.identity().query_string(&token);
    let signature = chat.sign_query(&query, &body);
    let url = format!("{BASE}{PATH}?{query}&a_bogus={}", quote(&signature));
    let cookie = chat.identity().cookie_header();
    let user_agent = chat.identity().user_agent();
    if cookie.is_empty() || user_agent.is_empty() {
        return Err("豆包登录态不完整，请重新登录".into());
    }
    let referer = if conversation_id.is_empty() {
        format!("{BASE}/chat/local_placeholder")
    } else {
        format!("{BASE}/chat/{conversation_id}")
    };
    let http = chat.http_client().clone();
    let response = http
        .post(&url)
        .header(reqwest::header::CONTENT_TYPE, "application/json")
        .header(reqwest::header::USER_AGENT, user_agent)
        .header(reqwest::header::REFERER, referer)
        .header(
            reqwest::header::ACCEPT,
            "application/json, text/event-stream, */*",
        )
        .header(reqwest::header::ACCEPT_ENCODING, "identity")
        .header("agw-js-conv", "str, str")
        .header(reqwest::header::COOKIE, cookie)
        .body(body)
        .send()
        .await
        .map_err(|error| format!("请求豆包云电脑失败：{error}"))?;

    let set_cookies: Vec<String> = response
        .headers()
        .get_all(reqwest::header::SET_COOKIE)
        .iter()
        .filter_map(|value| value.to_str().ok().map(str::to_string))
        .collect();
    if !set_cookies.is_empty() {
        if let Err(error) = chat.identity_mut().merge_set_cookies(&set_cookies) {
            eprintln!("[doubao-work] 保存轮换 Cookie 失败：{error}");
        }
    }
    let rotated = response
        .headers()
        .get("x-ms-token")
        .and_then(|value| value.to_str().ok())
        .map(str::to_string);
    if let Some(token) = rotated {
        chat.adopt_ms_token(&token);
    }

    let status = response.status();
    if !status.is_success() {
        let body = response.text().await.unwrap_or_default();
        let snippet: String = body.chars().take(300).collect();
        if let Some(event) = risk::from_http_status(status.as_u16(), &snippet) {
            return Err(event.detail());
        }
        return Err(format!("豆包云电脑返回 {status}：{snippet}"));
    }

    let mut stream = response.bytes_stream();
    let mut parser = sse::Parser::new();
    let mut reducer = WorkReducer::new();
    let total_deadline = tokio::time::Instant::now() + TOTAL_TIMEOUT;
    let mut idle_deadline = tokio::time::Instant::now() + IDLE_TIMEOUT;
    let mut interrupted = false;
    'reading: while tokio::time::Instant::now() < total_deadline {
        if !should_continue() {
            interrupted = true;
            break;
        }
        let now = tokio::time::Instant::now();
        if now >= idle_deadline {
            return Err("等待云电脑响应超时".into());
        }
        let slice = (idle_deadline - now).min(Duration::from_millis(250));
        let next = tokio::time::timeout(slice, stream.next()).await;
        let chunk = match next {
            Err(_) => continue,
            Ok(None) => break,
            Ok(Some(Err(error))) => return Err(format!("读取云电脑响应中断：{error}")),
            Ok(Some(Ok(chunk))) => chunk,
        };
        idle_deadline = tokio::time::Instant::now() + IDLE_TIMEOUT;
        for event in parser.feed(&chunk) {
            handle_event(chat, &mut reducer, &event, on_block)?;
            if reducer.ended() {
                break 'reading;
            }
        }
    }
    if tokio::time::Instant::now() >= total_deadline {
        return Err("云电脑任务超时".into());
    }
    if let Some(event) = parser.finish() {
        handle_event(chat, &mut reducer, &event, on_block)?;
    }
    let outcome = reducer.outcome();
    if outcome.answer.trim().is_empty() && !outcome.answer_finished && !interrupted {
        let events = outcome.events.values().sum::<usize>();
        return Err(if events == 0 {
            "云电脑没有返回任何数据（登录态或接口可能已变化）".into()
        } else {
            "云电脑任务已结束，但没有返回正文".into()
        });
    }
    Ok(outcome)
}

fn handle_event(
    chat: &mut Chat,
    reducer: &mut WorkReducer,
    event: &sse::Event,
    on_block: &mut (dyn FnMut(&WorkBlock) + Send),
) -> Result<(), String> {
    if event.name == "SSE_ACK" {
        if let Some((conversation, section)) = sse::ack(&event.data) {
            let session = chat.session_mut();
            if !conversation.is_empty() {
                session.conversation_id = conversation;
            }
            if !section.is_empty() {
                session.section_id = section;
            }
        }
    }
    if event.name == "STREAM_MSG_NOTIFY" {
        if let Some(index) = sse::message_index(&event.data) {
            chat.session_mut().last_index = Some(index);
        }
    }
    for block in reducer.apply(event) {
        on_block(&block);
    }
    if let Some(error) = reducer.take_error() {
        return Err(error);
    }
    Ok(())
}
