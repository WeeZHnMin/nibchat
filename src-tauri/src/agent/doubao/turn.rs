//! 一轮「智能体式」豆包对话的编排。
//!
//! 网页协议一次请求只回一条消息，没有 tool_calls。所以要做出多轮工具调用，
//! 只能由我们这一层把「发消息 → 模型要工具 → 我们执行 → 结果当新消息发回去」
//! 串成循环。好在豆包的上下文保存在服务端：同一个 `conversation_id` 下，
//! 每次新消息都能看到之前的全部内容，所以工具结果天然能接上。
//!
//! ```text
//! 用户消息(首轮带工具清单)
//!    ↓
//! 第1轮 ← 模型输出正文 + ```litechat-tool 块
//!    ↓ 过滤掉块（不给用户看），解析成调用
//! 执行工具（只读工具免审批）
//!    ↓ 结果拼成「下一条用户消息」
//! 第2轮 ← 模型看到结果，继续要工具或给出最终答复
//!    ↓ 没有工具块 = 结束
//! ```
//!
//! 与旧链路的关系：**并列，不共享**。事件名、`ActiveStreams`、审批、工具执行
//! 全都复用现成的，所以前端渲染、落库、停止按钮零改动。

use tauri::{AppHandle, Emitter, Manager};

use super::body::Mode;
use super::client::{Chat, Outcome, Session};
use super::filter::{Chunk, ToolFilter};
use super::identity::Identity;
use super::tools::{self, Intent};
use crate::agent::chat::ActiveStreams;
use crate::agent::{models, permissions, projection};
use crate::app::storage::{RemoteSession, Storage, StoredMessage};
use crate::tools::mcp::McpManager;

const PROVIDER: &str = "doubao";

/// 一条用户消息最多引发几轮「模型要工具 + 我们执行」。
/// 每轮都是一次真实请求，所以比 OpenAI 链路的 200 保守得多。
const MAX_ROUNDS: usize = 8;
/// 两轮之间的最小间隔，避免同账号连打触发风控。
const MIN_INTERVAL_MS: u64 = 1_500;
/// 补课时最多带多少条消息 / 多少字（从最近的往前取）。
const MAX_CATCH_UP_MESSAGES: usize = 30;
const MAX_CATCH_UP_CHARS: usize = 12_000;
/// 单条补课消息截断到多少字。
const MAX_CATCH_UP_MESSAGE_CHARS: usize = 1_500;

#[derive(Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct DeltaPayload {
    stream_id: String,
    text: String,
}

#[derive(Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct DonePayload {
    stream_id: String,
}

#[derive(Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct ErrorPayload {
    stream_id: String,
    message: String,
}

#[derive(Clone, serde::Serialize)]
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

/// 界面状态：协议、档位、是否已建立远端上下文。
#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DoubaoStatus {
    pub protocol: String,
    pub mode: String,
    pub logged_in: bool,
    /// 当前会话是否已经和豆包建立了上下文
    pub has_remote: bool,
    /// 是否允许模型调用本地工具
    pub allow_tools: bool,
}

/// 豆包链路发一轮。返回 `streamId`，与 `send_chat` 的契约一致。
#[tauri::command]
pub async fn doubao_send_chat(app: AppHandle, conversation_id: String) -> Result<String, String> {
    // 协议是「每个会话自己的选择」，所以这里看会话，不看全局配置
    let (protocol, doubao_mode) = app
        .state::<Storage>()
        .conversation_provider(&conversation_id)?
        .ok_or_else(|| "会话不存在".to_string())?;
    if protocol != "doubao" {
        return Err("这个会话用的是 OpenAI 兼容协议；在输入栏的模型菜单里切到豆包再发".into());
    }

    let (user_id, text) = last_user_message(&app, &conversation_id)?;
    let stream_id = uuid::Uuid::new_v4().to_string();
    app.state::<ActiveStreams>().register(&stream_id)?;

    let handle = app.clone();
    let id = stream_id.clone();
    tauri::async_runtime::spawn(async move {
        let result = run(
            handle.clone(),
            conversation_id,
            user_id,
            text,
            id.clone(),
            doubao_mode,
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

/// 丢掉远端上下文（下一轮会新建一个豆包会话）。
#[tauri::command]
pub fn doubao_reset_remote(app: AppHandle, conversation_id: String) -> Result<(), String> {
    app.state::<Storage>().clear_remote_session(&conversation_id)
}

#[tauri::command]
pub fn doubao_status(
    app: AppHandle,
    conversation_id: Option<String>,
) -> Result<DoubaoStatus, String> {
    let config = models::doubao_config(&app);
    let logged_in = Identity::load_from_app(&app)
        .map(|identity| identity.is_logged_in())
        .unwrap_or(false);

    // 有会话就看会话自己的选择，没有就报全局默认
    let mut protocol = models::protocol(&app).as_str().to_string();
    let mut mode = config.mode.clone();
    let mut has_remote = false;
    if let Some(id) = conversation_id.as_deref() {
        if let Ok(Some((conversation_protocol, conversation_mode))) =
            app.state::<Storage>().conversation_provider(id)
        {
            protocol = conversation_protocol;
            if let Some(value) = conversation_mode {
                mode = value;
            }
        }
        has_remote = app
            .state::<Storage>()
            .remote_session(id)
            .ok()
            .flatten()
            .is_some();
    }

    Ok(DoubaoStatus {
        protocol,
        mode,
        logged_in,
        has_remote,
        allow_tools: config.allow_tools,
    })
}

async fn run(
    app: AppHandle,
    conversation_id: String,
    user_id: String,
    user_text: String,
    stream_id: String,
    doubao_mode: Option<String>,
) -> Result<(), String> {
    // 档位也是会话自己的；没存过就用全局默认
    let mode = doubao_mode
        .as_deref()
        .and_then(Mode::parse)
        .unwrap_or_else(|| mode_of(&app));
    let config = models::doubao_config(&app);
    let identity = Identity::load_from_app(&app)?;
    let mut chat = Chat::open(identity)?;
    let synced = restore_session(&app, &conversation_id, &mut chat)?;

    // 工具清单只在「新会话的第一条消息」里注入一次；之后靠服务端上下文记着
    let fresh_remote = chat.session().is_new();
    let mut prompt = String::new();
    if fresh_remote && config.allow_tools {
        prompt.push_str(&tools::manifest());
        prompt.push_str("\n\n");
    }
    if let Some(block) = catch_up_block(&app, &conversation_id, &user_id, synced.as_deref())? {
        prompt.push_str(&block);
        prompt.push_str("\n\n");
    }
    prompt.push_str(&user_text);

    let mut sent_chars = 0usize;

    for round in 0..MAX_ROUNDS {
        if round > 0 {
            tokio::time::sleep(std::time::Duration::from_millis(MIN_INTERVAL_MS)).await;
        }
        if !is_active(&app, &stream_id) {
            return Ok(());
        }

        let blocks = stream_round(&app, &mut chat, &prompt, mode, &stream_id).await?;
        if blocks.is_empty() {
            // 没有工具块 = 模型已经给出最终答复
            save_session(&app, &conversation_id, chat.session(), &user_id)?;
            return Ok(());
        }

        let mut results: Vec<(String, String)> = Vec::new();
        let mut parse_errors: Vec<String> = Vec::new();

        for (index, block) in blocks.iter().enumerate() {
            let intent = match tools::parse(block) {
                Ok(intent) => intent,
                Err(error) => {
                    parse_errors.push(error);
                    continue;
                }
            };

            if !tools::EXPOSED.contains(&intent.name.as_str()) {
                results.push((
                    intent.name.clone(),
                    format!(
                        "这个工具在当前链路不可用：{}。可用的只有 {}。",
                        intent.name,
                        tools::EXPOSED.join(" / ")
                    ),
                ));
                continue;
            }

            let call_id = format!("tp_{round}_{index}");
            emit_tool(&app, &stream_id, &call_id, &intent, "running", None, None);
            let (output, error) = execute(&app, &intent).await;
            emit_tool(
                &app,
                &stream_id,
                &call_id,
                &intent,
                "done",
                Some(output.clone()),
                error,
            );
            results.push((intent.name.clone(), output));
        }

        // 一个都没解析出来：给它一次改格式的机会，而不是直接断掉
        if results.is_empty() && !parse_errors.is_empty() {
            prompt = format!(
                "【格式错误】\n{}\n\n请只输出一个合法的 litechat-tool 块，内容是一行 JSON，例如：\n\n```litechat-tool\n{{\"name\":\"read_file\",\"args\":{{\"path\":\"README.md\"}}}}\n```",
                parse_errors.join("\n")
            );
            continue;
        }

        prompt = tools::format_results(&results);
        // 每轮工具执行完就落一次游标：中途崩溃/关窗也能从正确的位置续上
        save_session(&app, &conversation_id, chat.session(), &user_id)?;
        sent_chars += prompt.chars().count();
        if sent_chars > tools::MAX_TOTAL_RESULT_CHARS {
            emit_delta(
                &app,
                &stream_id,
                "\n\n（这轮工具输出太多了，先停一下。可以让我继续，或者直接把结论告诉我。）",
            );
            save_session(&app, &conversation_id, chat.session(), &user_id)?;
            return Ok(());
        }
    }

    emit_delta(
        &app,
        &stream_id,
        "\n\n（已达到工具调用轮数上限，先停在这里。可以再说「继续」。）",
    );
    save_session(&app, &conversation_id, chat.session(), &user_id)?;
    Ok(())
}

/// 发一轮，边推正文边把工具块收集起来。
async fn stream_round(
    app: &AppHandle,
    chat: &mut Chat,
    prompt: &str,
    mode: Mode,
    stream_id: &str,
) -> Result<Vec<String>, String> {
    let mut filter = ToolFilter::new();
    let mut blocks: Vec<String> = Vec::new();

    let outcome: Outcome = {
        let mut on_delta = |chunk: &str| {
            for item in filter.push(chunk) {
                match item {
                    Chunk::Text(text) => emit_delta(app, stream_id, &text),
                    Chunk::Block(block) => blocks.push(block),
                }
            }
        };
        let check_app = app.clone();
        let check_id = stream_id.to_string();
        let should_continue = move || check_app.state::<ActiveStreams>().is_active(&check_id);
        chat.send_streaming(prompt, mode, &should_continue, &mut on_delta)
            .await?
    };

    for item in filter.finish() {
        match item {
            Chunk::Text(text) => emit_delta(app, stream_id, &text),
            Chunk::Block(block) => blocks.push(block),
        }
    }

    let _ = outcome.answer_finished;
    Ok(blocks)
}

/// 执行一个工具调用，返回 (给模型看的输出, 给界面看的错误)。
async fn execute(app: &AppHandle, intent: &Intent) -> (String, Option<String>) {
    let args_text = intent.args_text();
    let granted = permissions::ensure_allowed(app, &intent.name, tools::SERVER, &args_text).await;
    match granted {
        Ok(()) => {
            let result = app
                .state::<McpManager>()
                .call_with_media(app, tools::SERVER, &intent.name, intent.args.clone(), None)
                .await;
            match result {
                Ok(text) => (text, None),
                Err(message) => (format!("工具执行失败：{message}"), Some(message)),
            }
        }
        Err(message) => (
            format!("工具执行失败（未获授权）：{message}"),
            Some(message),
        ),
    }
}

fn emit_delta(app: &AppHandle, stream_id: &str, text: &str) {
    if text.is_empty() {
        return;
    }
    let _ = app.emit(
        "chat://delta",
        DeltaPayload {
            stream_id: stream_id.to_string(),
            text: text.to_string(),
        },
    );
}

#[allow(clippy::too_many_arguments)]
fn emit_tool(
    app: &AppHandle,
    stream_id: &str,
    id: &str,
    intent: &Intent,
    phase: &str,
    result: Option<String>,
    error: Option<String>,
) {
    let _ = app.emit(
        "chat://tool-call",
        ToolCallPayload {
            stream_id: stream_id.to_string(),
            id: id.to_string(),
            name: intent.name.clone(),
            server: tools::SERVER.to_string(),
            arguments: intent.args_text(),
            phase: phase.to_string(),
            result: result.map(|text| tools::truncate(&text, 4_000)),
            error,
        },
    );
}

fn is_active(app: &AppHandle, stream_id: &str) -> bool {
    app.state::<ActiveStreams>().is_active(stream_id)
}

fn mode_of(app: &AppHandle) -> Mode {
    Mode::parse(&models::doubao_config(app).mode).unwrap_or(Mode::Fast)
}

fn last_user_message(app: &AppHandle, conversation_id: &str) -> Result<(String, String), String> {
    let stored = app.state::<Storage>().messages(conversation_id)?;
    let Some(message) = stored.iter().rev().find(|item| item.role == "user") else {
        return Err("会话里没有用户消息".into());
    };
    Ok((message.id.clone(), user_text_of(message)?))
}

fn user_text_of(message: &StoredMessage) -> Result<String, String> {
    let mut text = projection::message_text(&message.parts);
    if text.trim().is_empty() {
        return Err("豆包模式暂时只能接收文字，这条消息没有文本内容".into());
    }

    // 附件目前传不过去（协议没有上传通道），如实告诉模型，别让它假装看过
    let attachments = count_attachments(&message.parts);
    if attachments > 0 {
        text.push_str(&format!(
            "\n\n（这条消息还附带了 {attachments} 个文件，你暂时读不到它们的内容；如果用户问起，请让他把关键内容贴成文字。）"
        ));
    }
    Ok(text)
}

/// 远端还没见过的消息。
///
/// 从「它最后看到的那条」之后开始；紧跟其后的那条助手回复要丢掉——那是它自己
/// 说过的话（回复由前端在本轮结束后才写库，所以一定排在后面）。
/// 当前这条用户消息不进补课包，它会被单独发出去。
fn unread_messages<'a>(
    stored: &'a [StoredMessage],
    synced_id: Option<&str>,
    current_id: &str,
) -> Vec<&'a StoredMessage> {
    let position = synced_id.and_then(|id| stored.iter().position(|item| item.id == id));
    let (start, drop_own_reply) = match position {
        Some(index) => ((index + 1).min(stored.len()), true),
        None => (0, false),
    };

    let mut items: Vec<&StoredMessage> = stored[start..].iter().collect();
    if drop_own_reply && items.first().map(|item| item.role.as_str()) == Some("assistant") {
        items.remove(0);
    }
    items.retain(|item| item.id != current_id);
    items
}

/// 把补课内容拼成一段话。从最近的往前取，超过上限就丢最早的。
fn format_catch_up(items: &[&StoredMessage]) -> Option<String> {
    let mut lines: Vec<(String, String)> = Vec::new();
    for item in items {
        let text = projection::message_text(&item.parts);
        let text = text.trim();
        if text.is_empty() {
            continue;
        }
        lines.push((
            item.role.clone(),
            tools::truncate(text, MAX_CATCH_UP_MESSAGE_CHARS),
        ));
    }
    if lines.is_empty() {
        return None;
    }

    let total = lines.len();
    let mut kept: Vec<(String, String)> = Vec::new();
    let mut chars = 0usize;
    for (role, text) in lines.into_iter().rev() {
        chars += text.chars().count();
        if !kept.is_empty() && (kept.len() >= MAX_CATCH_UP_MESSAGES || chars > MAX_CATCH_UP_CHARS) {
            break;
        }
        kept.push((role, text));
    }
    let omitted = kept.len() < total;
    kept.reverse();

    let mut block = String::from("【这段时间你和用户的对话你没参与，先同步给你】");
    if omitted {
        block.push_str("\n（更早的内容已省略）");
    }
    for (role, text) in &kept {
        let who = if role == "assistant" { "你" } else { "用户" };
        block.push_str(&format!("\n\n{who}：{text}"));
    }
    block.push_str("\n\n（以上是补给你的历史。下面是用户现在的新消息，请结合上面的内容回答。）");
    Some(block)
}

/// 需要给远端补的课（没有就返回 None）。
fn catch_up_block(
    app: &AppHandle,
    conversation_id: &str,
    current_id: &str,
    synced_id: Option<&str>,
) -> Result<Option<String>, String> {
    let stored = app.state::<Storage>().messages(conversation_id)?;
    let items = unread_messages(&stored, synced_id, current_id);
    Ok(format_catch_up(&items))
}

fn count_attachments(parts: &serde_json::Value) -> usize {
    parts
        .as_array()
        .map(|items| {
            items
                .iter()
                .filter(|part| {
                    matches!(
                        part.get("type").and_then(|value| value.as_str()),
                        Some("file") | Some("folder") | Some("image")
                    )
                })
                .count()
        })
        .unwrap_or(0)
}

/// 恢复远端游标，同时把「它最后看到的那条消息」带出来。
fn restore_session(
    app: &AppHandle,
    conversation_id: &str,
    chat: &mut Chat,
) -> Result<Option<String>, String> {
    let Some(saved) = app.state::<Storage>().remote_session(conversation_id)? else {
        return Ok(None);
    };
    if saved.provider != PROVIDER || saved.remote_id.is_empty() {
        return Ok(None);
    }
    chat.set_session(Session {
        conversation_id: saved.remote_id,
        section_id: saved.section_id,
        last_index: saved.last_index,
    });
    Ok(saved.synced_message_id)
}

fn save_session(
    app: &AppHandle,
    conversation_id: &str,
    session: &Session,
    synced_message_id: &str,
) -> Result<(), String> {
    if session.conversation_id.is_empty() {
        return Ok(());
    }
    app.state::<Storage>().save_remote_session(&RemoteSession {
        conversation_id: conversation_id.to_string(),
        provider: PROVIDER.to_string(),
        remote_id: session.conversation_id.clone(),
        section_id: session.section_id.clone(),
        last_index: session.last_index,
        synced_message_id: Some(synced_message_id.to_string()),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn msg(id: &str, role: &str, text: &str) -> StoredMessage {
        StoredMessage {
            id: id.into(),
            conversation_id: "c".into(),
            role: role.into(),
            parts: serde_json::json!([{"type": "text", "text": text}]),
            created_at: 1,
        }
    }

    #[test]
    fn catch_up_skips_what_the_remote_already_said() {
        // u1/a1 是豆包自己那轮；切到 OpenAI 后 u2/a2；现在发 u3
        let stored = vec![
            msg("u1", "user", "一"),
            msg("a1", "assistant", "一回复"),
            msg("u2", "user", "二"),
            msg("a2", "assistant", "二回复"),
            msg("u3", "user", "三"),
        ];
        let items = unread_messages(&stored, Some("u1"), "u3");
        let ids: Vec<&str> = items.iter().map(|item| item.id.as_str()).collect();
        assert_eq!(ids, vec!["u2", "a2"], "自己的回复要被跳过，当前消息也不进补课包");

        let block = format_catch_up(&items).unwrap();
        assert!(block.starts_with("【这段时间你和用户的对话你没参与"));
        assert!(block.contains("用户：二"));
        assert!(block.contains("你：二回复"));
        assert!(!block.contains("一回复"), "不该把豆包自己说过的话再发回去");
        assert!(block.contains("下面是用户现在的新消息"));
    }

    #[test]
    fn nothing_to_catch_up_when_nothing_happened_meanwhile() {
        // 连续两次都在豆包：synced 就是上一条用户消息，中间只有它自己的回复
        let stored = vec![
            msg("u1", "user", "一"),
            msg("a1", "assistant", "一回复"),
            msg("u2", "user", "二"),
        ];
        assert!(unread_messages(&stored, Some("u1"), "u2").is_empty());
    }

    #[test]
    fn fresh_remote_takes_everything_before_current() {
        // 会话是从 OpenAI 开始的，第一次切到豆包：之前的全部补上（首条助手回复也是真的）
        let stored = vec![
            msg("u1", "user", "一"),
            msg("a1", "assistant", "一回复"),
            msg("u2", "user", "二"),
        ];
        let items = unread_messages(&stored, None, "u2");
        let ids: Vec<&str> = items.iter().map(|item| item.id.as_str()).collect();
        assert_eq!(ids, vec!["u1", "a1"]);
    }

    #[test]
    fn catch_up_keeps_only_the_most_recent_messages() {
        let stored: Vec<StoredMessage> = (0..40)
            .map(|index| {
                let role = if index % 2 == 0 { "user" } else { "assistant" };
                msg(&format!("m{index}"), role, &format!("第{index}条"))
            })
            .collect();
        let items: Vec<&StoredMessage> = stored.iter().collect();
        let block = format_catch_up(&items).unwrap();
        assert!(block.contains("更早的内容已省略"));
        assert!(block.contains("第39条"), "最近的必须在");
        assert!(!block.contains("第0条"), "最早的该被丢掉");
    }

    #[test]
    fn catch_up_ignores_empty_messages_and_returns_none() {
        let stored = [
            StoredMessage {
                id: "u1".into(),
                conversation_id: "c".into(),
                role: "user".into(),
                parts: serde_json::json!([{"type": "tool", "name": "read_file"}]),
                created_at: 1,
            },
            msg("u2", "user", "  "),
        ];
        let items: Vec<&StoredMessage> = stored.iter().collect();
        assert!(format_catch_up(&items).is_none());
    }

    #[test]
    fn user_text_notes_attachments() {
        let message = StoredMessage {
            id: "u".into(),
            conversation_id: "c".into(),
            role: "user".into(),
            parts: serde_json::json!([
                {"type": "text", "text": "看下这个"},
                {"type": "file", "name": "a.pdf"}
            ]),
            created_at: 1,
        };
        let text = user_text_of(&message).unwrap();
        assert!(text.contains("看下这个"));
        assert!(text.contains("附带了 1 个文件"));
    }

    #[test]
    fn counts_only_attachment_parts() {
        let parts = serde_json::json!([
            {"type": "text", "text": "看下这个"},
            {"type": "image", "mime": "image/png", "data": "x"},
            {"type": "file", "name": "a.pdf", "path": "uploads/a.pdf"},
            {"type": "folder", "name": "proj"},
            {"type": "tool", "name": "read_file"}
        ]);
        assert_eq!(count_attachments(&parts), 3);
        assert_eq!(count_attachments(&serde_json::json!([])), 0);
        assert_eq!(count_attachments(&serde_json::json!({})), 0);
    }

    /// 真机验证「模型是否愿意按约定输出工具块」，以及回灌结果后能否收尾。
    ///
    /// `cargo test -- --ignored doubao_live_tool_protocol --nocapture`
    #[test]
    #[ignore]
    fn doubao_live_tool_protocol() {
        let path = std::env::var("LITECHAT_DOUBAO_IDENTITY")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|_| {
                let home = std::env::var("USERPROFILE")
                    .or_else(|_| std::env::var("HOME"))
                    .unwrap_or_default();
                std::path::PathBuf::from(home)
                    .join("LiteChat")
                    .join(super::super::identity::FILE_NAME)
            });
        let identity = Identity::load(&path).expect("登录态应能读取");
        let mut chat = Chat::open(identity).expect("客户端初始化失败");

        // 第一轮：给清单 + 一个明确要求用工具的任务
        let prompt = format!(
            "{}\n\n请读一下项目根目录下的 README.md，然后告诉我第一行内容。",
            tools::manifest()
        );
        let first = tauri::async_runtime::block_on(chat.send(&prompt, Mode::Fast))
            .expect("第一轮失败");
        println!("--- 第一轮原文 ---\n{}", first.text);

        let mut filter = ToolFilter::new();
        let mut chunks = filter.push(&first.text);
        chunks.extend(filter.finish());
        let blocks: Vec<String> = chunks
            .into_iter()
            .filter_map(|chunk| match chunk {
                Chunk::Block(block) => Some(block),
                Chunk::Text(_) => None,
            })
            .collect();
        assert!(
            !blocks.is_empty(),
            "模型没有按约定输出工具块，原文：{}",
            first.text
        );

        let intent = tools::parse(&blocks[0]).expect("工具块应能解析");
        println!("--- 解析出调用 ---\n{} {}", intent.name, intent.args);
        assert!(
            tools::EXPOSED.contains(&intent.name.as_str()),
            "调用了未暴露的工具：{}",
            intent.name
        );

        // 第二轮：把（假的）执行结果发回去，看它是否收尾
        let follow = tools::format_results(&[(intent.name.clone(), "1\t# LiteChat".to_string())]);
        let second = tauri::async_runtime::block_on(chat.send(&follow, Mode::Fast))
            .expect("第二轮失败");
        println!("--- 第二轮原文 ---\n{}", second.text);

        let mut filter = ToolFilter::new();
        let mut again = filter.push(&second.text);
        again.extend(filter.finish());
        let more = again
            .into_iter()
            .filter(|chunk| matches!(chunk, Chunk::Block(_)))
            .count();
        assert_eq!(more, 0, "给了结果之后不该再要工具");
        assert!(!second.text.trim().is_empty());
    }
}
