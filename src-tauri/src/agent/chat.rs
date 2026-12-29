use crate::tools::mcp::{self, McpManager};
use crate::agent::models;
use crate::agent::providers::{self, ChatMessage, ContentPart, ProviderConfig, StreamEvent, ToolCall};
use crate::app::storage::Storage;
use super::media::{QueuedImages, StreamMedia};
use super::projection::build_messages_with;
use super::document::text::truncate_keep_ends;
use serde::Serialize;
use std::sync::Mutex;
use tauri::{AppHandle, Emitter, Manager};

const MAX_TOOL_ROUNDS: usize = 200;
const MAX_TOOL_CALLS: usize = 500;

#[derive(Default)]
pub struct ActiveStreams(Mutex<Vec<String>>);

#[derive(Default)]
pub struct QueuedInput(Mutex<std::collections::HashMap<String, Vec<String>>>);

impl ActiveStreams {
    pub fn register(&self, stream_id: &str) -> Result<(), String> {
        self.0
            .lock()
            .map_err(|error| error.to_string())?
            .push(stream_id.to_string());
        Ok(())
    }

    pub fn unregister(&self, stream_id: &str) {
        if let Ok(mut active) = self.0.lock() {
            active.retain(|item| item != stream_id);
        }
    }

    pub fn is_active(&self, stream_id: &str) -> bool {
        self.0
            .lock()
            .map(|active| active.iter().any(|item| item == stream_id))
            .unwrap_or(false)
    }
}

impl QueuedInput {
    fn push(&self, stream_id: &str, text: String) {
        if let Ok(mut map) = self.0.lock() {
            map.entry(stream_id.to_string()).or_default().push(text);
        }
    }

    pub(crate) fn take(&self, stream_id: &str) -> Vec<String> {
        self.0
            .lock()
            .ok()
            .and_then(|mut map| map.remove(stream_id))
            .unwrap_or_default()
    }

    fn drop_stream(&self, stream_id: &str) {
        if let Ok(mut map) = self.0.lock() {
            map.remove(stream_id);
        }
    }
}

#[tauri::command]
pub fn queue_user_input(
    app: AppHandle,
    stream_id: String,
    text: String,
) -> Result<(), String> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Err("不能发送空消息".into());
    }
    if !is_active(&app, &stream_id) {
        return Err("这条回复已经结束".into());
    }
    app.state::<QueuedInput>()
        .push(&stream_id, trimmed.to_string());
    Ok(())
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct DeltaPayload {
    stream_id: String,
    text: String,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct ReasoningPayload {
    stream_id: String,
    text: String,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct ToolCallPayload {
    stream_id: String,
    id: String,
    name: String,
    server: String,
    arguments: String,
    phase: String,
    result: Option<String>,
    error: Option<String>,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct InputAcceptedPayload {
    stream_id: String,
    text: String,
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

#[tauri::command]
pub async fn send_chat(
    app: AppHandle,
    conversation_id: String,
    skill: Option<String>,
) -> Result<String, String> {
    let config = models::snapshot(&app)?;
    let provider = ProviderConfig {
        base_url: config.base_url,
        model: config.model,
        api_key: config.api_key,
        reasoning_effort: config.reasoning_effort,
    };
    let stored = {
        let storage = app.state::<Storage>();
        storage.messages(&conversation_id)?
    };
    if stored.is_empty() {
        return Err("会话里没有消息".into());
    }
    let mut system = super::projection::system_prompt(&app);
    // 有后台任务在跑：告诉模型去查，否则它不知道还有东西没结束。
    if let Some(note) = crate::tools::background::pending_note() {
        system.push_str("

");
        system.push_str(&note);
    }
    let memory = crate::feature::memory::context_block(&app);
    if !memory.is_empty() {
        system.push_str("\n\n");
        system.push_str(&memory);
    }
    let skills = crate::feature::skills::context_block(&app);
    if !skills.is_empty() {
        system.push_str("\n\n");
        system.push_str(&skills);
    }
    let knowledge = crate::feature::cloud::context_hint(&app);
    if !knowledge.is_empty() {
        system.push_str("\n\n");
        system.push_str(&knowledge);
    }
    if skill.as_deref() == Some("rag") {
        let hint = crate::feature::cloud::rag_skill_hint(&app);
        if !hint.is_empty() {
            system.push_str("\n\n");
            system.push_str(&hint);
        }
    }
    let messages = build_messages_with(stored, &system);
    let stream_id = uuid::Uuid::new_v4().to_string();
    {
        let state = app.state::<ActiveStreams>();
        let mut active = state.0.lock().map_err(|error| error.to_string())?;
        active.push(stream_id.clone());
    }
    let handle = app.clone();
    let id = stream_id.clone();
    let recall_allowed = app
        .state::<Storage>()
        .conversation_provider(&conversation_id)
        .ok()
        .flatten()
        .map(|(protocol, _)| protocol != "doubao_work")
        .unwrap_or(true);
    tauri::async_runtime::spawn(async move {
        let mut messages = messages;
        if recall_allowed {
            let user_text = last_user_text(&messages);
            if let Some(block) =
                crate::feature::chat_recall::retrieve_block(&handle, &conversation_id, &user_text)
                    .await
            {
                crate::feature::chat_recall::inject_into_messages(&mut messages, &block);
            }
        }
        let result = run_turn(handle.clone(), provider, messages, id.clone()).await;
        {
            let state = handle.state::<ActiveStreams>();
            if let Ok(mut active) = state.0.lock() {
                active.retain(|item| item != &id);
            };
        }
        handle.state::<QueuedInput>().drop_stream(&id);
        handle.state::<QueuedImages>().drop_stream(&id);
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

fn last_user_text(messages: &[ChatMessage]) -> String {
    messages
        .iter()
        .rev()
        .find(|message| message.role == "user")
        .and_then(|message| match &message.content {
            Some(providers::Content::Text(text)) => Some(text.clone()),
            Some(providers::Content::Parts(parts)) => parts.iter().find_map(|part| {
                if let ContentPart::Text { text } = part {
                    Some(text.clone())
                } else {
                    None
                }
            }),
            None => None,
        })
        .unwrap_or_default()
}

async fn run_turn(
    app: AppHandle,
    provider: ProviderConfig,
    mut messages: Vec<ChatMessage>,
    stream_id: String,
) -> Result<(), String> {
    let tools = app.state::<McpManager>().tools().await;
    let specs: Vec<providers::ToolSpec> = tools
        .iter()
        .map(|tool| {
            providers::tool_spec(
                mcp::tool_key(&tool.server, &tool.name),
                tool.description.clone(),
                tool.input_schema.clone(),
            )
        })
        .collect();
    let registry: std::collections::HashMap<String, (String, String)> = tools
        .iter()
        .map(|tool| {
            (
                mcp::tool_key(&tool.server, &tool.name),
                (tool.server.clone(), tool.name.clone()),
            )
        })
        .collect();

    app.state::<crate::agent::permissions::Permissions>()
        .begin_turn(&stream_id);
    let images = app.state::<QueuedImages>();
    let mut seen: Vec<String> = Vec::new();
    let mut executed = 0usize;
    for _ in 0..MAX_TOOL_ROUNDS {
        if !is_active(&app, &stream_id) {
            return Ok(());
        }
        drain_queued_input(&app, &stream_id, &mut messages);
        attach_queued_images(&app, &images, &stream_id, &mut messages)?;
        let calls = stream_once(&app, &provider, &messages, &specs, &stream_id).await?;
        if calls.is_empty() {
            answer_late_input(&app, &provider, &mut messages, &stream_id).await?;
            return Ok(());
        }
        if executed + calls.len() > MAX_TOOL_CALLS {
            return wrap_up(&app, &provider, &messages, &stream_id).await;
        }
        executed += calls.len();
        let signature: String = calls
            .iter()
            .map(|call| format!("{}({})", call.function.name, call.function.arguments))
            .collect::<Vec<_>>()
            .join("|");
        if seen.contains(&signature) {
            let repeats = repeats_of(&seen, &signature);
            messages.push(ChatMessage {
                role: "assistant".into(),
                content: None,
                tool_calls: Some(calls.clone()),
                tool_call_id: None,
            });
            for call in &calls {
                messages.push(ChatMessage::tool_result(
                    call.id.clone(),
                    "这次调用与之前完全相同，结果见上文。请直接使用已有结果，不要再重复调用。".into(),
                ));
            }
            if repeats >= 2 {
                return wrap_up(&app, &provider, &messages, &stream_id).await;
            }
            seen.push(signature);
            continue;
        }
        seen.push(signature);
        messages.push(ChatMessage {
            role: "assistant".into(),
            content: None,
            tool_calls: Some(calls.clone()),
            tool_call_id: None,
        });
        for (index, call) in calls.iter().enumerate() {
            // 用户打断或点了停止：剩下的调用不执行，但每个 tool_call 都必须补一条结果，
            // 否则下一轮请求会因为「tool_calls 没有对应的 tool 消息」被拒。
            if !is_active(&app, &stream_id) {
                for pending in &calls[index..] {
                    messages.push(ChatMessage::tool_result(
                        pending.id.clone(),
                        "用户中断了本轮执行，这个工具没有运行。".to_string(),
                    ));
                }
                return Ok(());
            }
            let Some((server, tool)) = registry.get(&call.function.name) else {
                messages.push(ChatMessage::tool_result(
                    call.id.clone(),
                    format!("未知工具：{}", call.function.name),
                ));
                continue;
            };
            let arguments: serde_json::Value = serde_json::from_str(&call.function.arguments)
                .unwrap_or_else(|_| serde_json::json!({}));
            let _ = app.emit(
                "chat://tool-call",
                ToolCallPayload {
                    stream_id: stream_id.clone(),
                    id: call.id.clone(),
                    name: tool.clone(),
                    server: server.clone(),
                    arguments: call.function.arguments.clone(),
                    phase: "running".into(),
                    result: None,
                    error: None,
                },
            );
            let outcome = match crate::agent::permissions::ensure_allowed(
                &app,
                &stream_id,
                tool,
                server,
                &call.function.arguments,
            )
            .await
            {
                Ok(()) => {
                    let media = StreamMedia::new(app.clone(), stream_id.clone());
                    app.state::<McpManager>()
                        .call_with_media_cancellable(
                            &app,
                            server,
                            tool,
                            arguments,
                            Some(std::sync::Arc::new(media)),
                            Some(cancel_flag(app.clone(), stream_id.clone())),
                        )
                        .await
                }
                Err(message) => Err(message),
            };
            // 用户点了停止：直接收尾，不把"已停止"当成一次正常工具结果再喂给模型。
            if !is_active(&app, &stream_id) {
                return Ok(());
            }
            let (output, error) = match outcome {
                Ok(text) => (text, None),
                Err(message) => (format!("工具执行失败：{message}"), Some(message)),
            };
            let _ = app.emit(
                "chat://tool-call",
                ToolCallPayload {
                    stream_id: stream_id.clone(),
                    id: call.id.clone(),
                    name: tool.clone(),
                    server: server.clone(),
                    arguments: call.function.arguments.clone(),
                    phase: "done".into(),
                    // 只是界面上的卡片预览，截断无所谓。
                    result: Some(truncate_keep_ends(&output, 4000)),
                    error,
                },
            );
            // 模型要看到的就是工具返回的原文，这里只兜底防止单条撑爆上下文。
            messages.push(ChatMessage::tool_result(
                call.id.clone(),
                truncate_keep_ends(&output, 200_000),
            ));
        }
    }
    wrap_up(&app, &provider, &messages, &stream_id).await
}

pub fn repeats_of(seen: &[String], signature: &str) -> usize {
    seen.iter().filter(|item| item.as_str() == signature).count()
}

fn attach_queued_images(
    app: &AppHandle,
    images: &QueuedImages,
    stream_id: &str,
    messages: &mut Vec<ChatMessage>,
) -> Result<(), String> {
    const MAX_IMAGES_PER_ROUND: usize = 4;
    const MAX_IMAGE_BYTES: u64 = 8 * 1024 * 1024;

    let paths = images.take(stream_id);
    if paths.is_empty() {
        return Ok(());
    }
    let root = app.state::<McpManager>().workspace();

    let mut parts = Vec::new();
    for path in paths.iter().take(MAX_IMAGES_PER_ROUND) {
        let target = match crate::app::paths::resolve(&root, path) {
            Ok(target) => target,
            Err(_) => continue,
        };
        let Ok(meta) = std::fs::metadata(&target) else {
            continue;
        };
        if meta.len() > MAX_IMAGE_BYTES {
            continue;
        }
        let Ok(bytes) = std::fs::read(&target) else {
            continue;
        };
        let extension = target
            .extension()
            .and_then(|value| value.to_str())
            .unwrap_or("png")
            .to_ascii_lowercase();
        let mime = match extension.as_str() {
            "jpg" | "jpeg" => "image/jpeg",
            "gif" => "image/gif",
            "webp" => "image/webp",
            _ => "image/png",
        };
        use base64::Engine;
        let data = base64::engine::general_purpose::STANDARD.encode(&bytes);
        parts.push(ContentPart::ImageUrl {
            image_url: providers::ImageUrl {
                url: format!("data:{mime};base64,{data}"),
            },
        });
    }

    if parts.is_empty() {
        return Ok(());
    }
    let mut content = vec![ContentPart::Text {
        text: "以下是刚才请求的图片内容：".into(),
    }];
    content.extend(parts);
    messages.push(ChatMessage::parts("user", content));
    Ok(())
}

pub(crate) fn drain_queued_input(
    app: &AppHandle,
    stream_id: &str,
    messages: &mut Vec<ChatMessage>,
) -> bool {
    let queued = app.state::<QueuedInput>().take(stream_id);
    if queued.is_empty() {
        return false;
    }
    for text in queued {
        let _ = app.emit(
            "chat://input-accepted",
            InputAcceptedPayload {
                stream_id: stream_id.to_string(),
                text: text.clone(),
            },
        );
        messages.push(ChatMessage::text("user", text));
    }
    true
}

/// 豆包链路用：取出排队消息，通知前端已送达，返回拼好的文本。
pub(crate) fn take_queued_text(app: &AppHandle, stream_id: &str) -> Option<String> {
    let queued = app.state::<QueuedInput>().take(stream_id);
    if queued.is_empty() {
        return None;
    }
    let mut joined = String::new();
    for text in queued {
        let _ = app.emit(
            "chat://input-accepted",
            InputAcceptedPayload {
                stream_id: stream_id.to_string(),
                text: text.clone(),
            },
        );
        if !joined.is_empty() {
            joined.push_str("

");
        }
        joined.push_str(&text);
    }
    Some(joined)
}

async fn answer_late_input(
    app: &AppHandle,
    provider: &ProviderConfig,
    messages: &mut Vec<ChatMessage>,
    stream_id: &str,
) -> Result<(), String> {
    const MAX_LATE_ROUNDS: usize = 3;
    for _ in 0..MAX_LATE_ROUNDS {
        if !is_active(app, stream_id) {
            return Ok(());
        }
        if !drain_queued_input(app, stream_id, messages) {
            return Ok(());
        }
        stream_once(app, provider, messages, &[], stream_id).await?;
    }
    Ok(())
}

async fn wrap_up(
    app: &AppHandle,
    provider: &ProviderConfig,
    messages: &[ChatMessage],
    stream_id: &str,
) -> Result<(), String> {
    let mut final_messages = messages.to_vec();
    final_messages.push(ChatMessage::text(
        "user",
        "工具调用次数已达上限，不能再继续调用工具了。请根据已经获得的信息直接给出最终答复；\
         如果任务尚未完成，请说明已完成的部分、还差什么，以及建议用户下一步怎么做。",
    ));
    stream_once(app, provider, &final_messages, &[], stream_id).await?;
    Ok(())
}

async fn stream_once(
    app: &AppHandle,
    provider: &ProviderConfig,
    messages: &[ChatMessage],
    specs: &[providers::ToolSpec],
    stream_id: &str,
) -> Result<Vec<ToolCall>, String> {
    let emit_handle = app.clone();
    let delta_id = stream_id.to_string();
    let call_holder = std::sync::Arc::new(Mutex::new(Vec::new()));
    let collector = call_holder.clone();
    providers::stream_chat(
        provider,
        messages.to_vec(),
        specs.to_vec(),
        move |event| {
            if !is_active(&emit_handle, &delta_id) {
                return false;
            }
            match event {
                StreamEvent::Delta(text) => {
                    let _ = emit_handle.emit(
                        "chat://delta",
                        DeltaPayload {
                            stream_id: delta_id.clone(),
                            text,
                        },
                    );
                }
                StreamEvent::Reasoning(text) => {
                    let _ = emit_handle.emit(
                        "chat://reasoning",
                        ReasoningPayload {
                            stream_id: delta_id.clone(),
                            text,
                        },
                    );
                }
                StreamEvent::ToolCalls(calls) => {
                    if let Ok(mut guard) = collector.lock() {
                        guard.extend(calls);
                    }
                }
                StreamEvent::Done => {}
            }
            true
        },
    )
    .await
    .map_err(|error| error.message())?;
    let calls = call_holder
        .lock()
        .map(|guard| guard.clone())
        .unwrap_or_default();
    Ok(calls)
}

/// 把「流是否还活着」包装成取消句柄，供长跑的工具轮询。
pub(crate) fn cancel_flag(app: AppHandle, stream_id: String) -> crate::tools::mcp::builtin::CancelFlag {
    let flag = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let watch = flag.clone();
    std::thread::spawn(move || loop {
        if watch.load(std::sync::atomic::Ordering::SeqCst) {
            return;
        }
        if !is_active(&app, &stream_id) {
            watch.store(true, std::sync::atomic::Ordering::SeqCst);
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(150));
    });
    flag
}

fn is_active(app: &AppHandle, stream_id: &str) -> bool {
    app.state::<ActiveStreams>()
        .0
        .lock()
        .map(|active| active.iter().any(|item| item == stream_id))
        .unwrap_or(false)
}

#[tauri::command]
pub fn cancel_stream(app: AppHandle, stream_id: String) -> Result<(), String> {
    let state = app.state::<ActiveStreams>();
    let mut active = state.0.lock().map_err(|error| error.to_string())?;
    active.retain(|item| item != &stream_id);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn payloads_serialize_with_camel_case_keys() {
        let delta = serde_json::to_value(DeltaPayload {
            stream_id: "abc".into(),
            text: "hi".into(),
        })
        .unwrap();
        assert_eq!(delta["streamId"], "abc");
        assert!(delta.get("stream_id").is_none());

        let done = serde_json::to_value(DonePayload {
            stream_id: "abc".into(),
        })
        .unwrap();
        assert_eq!(done["streamId"], "abc");

        let error = serde_json::to_value(ErrorPayload {
            stream_id: "abc".into(),
            message: "boom".into(),
        })
        .unwrap();
        assert_eq!(error["streamId"], "abc");
        assert_eq!(error["message"], "boom");
    }

    #[test]
    fn counts_repeated_calls() {
        let seen = vec!["a(1)".to_string(), "b(2)".to_string(), "a(1)".to_string()];
        assert_eq!(repeats_of(&seen, "a(1)"), 2);
        assert_eq!(repeats_of(&seen, "b(2)"), 1);
        assert_eq!(repeats_of(&seen, "c(3)"), 0);
    }

    #[test]
    fn queued_input_preserves_order_and_is_consumed_once() {
        let queue = QueuedInput::default();
        queue.push("s1", "第一条".into());
        queue.push("s1", "第二条".into());
        assert_eq!(queue.take("s1"), vec!["第一条", "第二条"]);
        assert!(queue.take("s1").is_empty());
    }

    #[test]
    fn queued_input_is_isolated_per_stream() {
        let queue = QueuedInput::default();
        queue.push("s1", "给第一条流".into());
        queue.push("s2", "给第二条流".into());
        assert_eq!(queue.take("s1"), vec!["给第一条流"]);
        assert_eq!(queue.take("s2"), vec!["给第二条流"]);
    }

    #[test]
    fn drop_stream_discards_leftovers() {
        let queue = QueuedInput::default();
        queue.push("s1", "没赶上".into());
        queue.drop_stream("s1");
        assert!(queue.take("s1").is_empty());
    }

    #[test]
    fn late_input_drain_reports_whether_anything_was_there() {
        let queue = QueuedInput::default();
        assert!(queue.take("s1").is_empty());
        queue.push("s1", "迟到的话".into());
        assert_eq!(queue.take("s1"), vec!["迟到的话"]);
        assert!(queue.take("s1").is_empty());
    }
    #[test]
    fn input_accepted_payload_uses_camel_case() {
        let value = serde_json::to_value(InputAcceptedPayload {
            stream_id: "abc".into(),
            text: "补充一句".into(),
        })
        .unwrap();
        assert_eq!(value["streamId"], "abc");
        assert_eq!(value["text"], "补充一句");
    }
}
