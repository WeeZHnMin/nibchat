use tauri::{AppHandle, Emitter, Manager};

use super::body::Mode;
use super::client::{Chat, Outcome, Session};
use super::filter::{Chunk, ToolFilter};
use super::identity::Identity;
use super::sse;
use super::tools::{self, Intent};
use crate::agent::chat::ActiveStreams;
use crate::agent::{models, permissions, projection};
use crate::app::storage::{RemoteSession, Storage, StoredMessage};
use crate::tools::mcp::McpManager;

const PROVIDER: &str = "doubao";

const MAX_ROUNDS: usize = 20;

const MIN_INTERVAL_MS: u64 = 500;

// 切到豆包时最多补发多少历史。豆包窗口 256k token，放宽到能装下很长一段对话；
// 真的超了会在补课块里写明"更早的内容已省略"，菜单里也会提示。
const MAX_CATCH_UP_MESSAGES: usize = 200;
const MAX_CATCH_UP_CHARS: usize = 60_000;

const MAX_CATCH_UP_MESSAGE_CHARS: usize = 4_000;

// 豆包把上下文存在服务端，旧会话里的系统提示改不掉；每轮补一句最靠近用户消息的
// 提醒，靠"就近优先"盖过它。
const CAPABILITY_NOTE: &str = "（提醒：你自带的联网搜索、查资料、画图都正常可用，需要就直接用，不要因为 LiteChat 有工具就放弃它们。引用网页要写成 [标题](https://…)。不要为了给用户看图去下载文件或执行命令。litechat-tool 只是操作本机文件的补充，不是替代品。）";

#[cfg(test)]
pub const CAPABILITY_NOTE_FOR_TEST: &str = CAPABILITY_NOTE;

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
struct ReasoningPayload {
    stream_id: String,
    text: String,
}

#[derive(Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct CitationsPayload {
    stream_id: String,
    sources: Vec<sse::Citation>,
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

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DoubaoStatus {
    pub protocol: String,
    pub mode: String,
    pub logged_in: bool,

    pub has_remote: bool,

    pub allow_tools: bool,
}

#[tauri::command]
pub async fn doubao_send_chat(app: AppHandle, conversation_id: String) -> Result<String, String> {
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

#[tauri::command]
pub fn doubao_status(
    app: AppHandle,
    conversation_id: Option<String>,
) -> Result<DoubaoStatus, String> {
    let config = models::doubao_config(&app);
    let logged_in = Identity::load_from_app(&app)
        .map(|identity| identity.is_logged_in())
        .unwrap_or(false);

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
    let mode = doubao_mode
        .as_deref()
        .and_then(Mode::parse)
        .unwrap_or_else(|| mode_of(&app));
    let config = models::doubao_config(&app);
    let identity = Identity::load_from_app(&app)?;
    let mut chat = Chat::open(identity)?;
    let synced = restore_session(&app, &conversation_id, &mut chat)?;

    let fresh_remote = chat.session().is_new();
    let mut prompt = String::new();
    if fresh_remote && config.allow_tools {
        prompt.push_str(&tools::manifest());
        prompt.push_str("\n\n");
    } else {
        prompt.push_str(CAPABILITY_NOTE);
        prompt.push_str("\n\n");
    }
    if let Some(block) = catch_up_block(&app, &conversation_id, &user_id, synced.as_deref())? {
        prompt.push_str(&block);
        prompt.push_str("\n\n");
    }
    prompt.push_str(&user_text);

    let mut sent_chars = 0usize;
    let mut seen: Vec<String> = Vec::new();

    for round in 0..MAX_ROUNDS {
        if round > 0 {
            tokio::time::sleep(std::time::Duration::from_millis(MIN_INTERVAL_MS)).await;
        }
        if !is_active(&app, &stream_id) {
            return Ok(());
        }

        let blocks = stream_round(&app, &mut chat, &prompt, mode, &stream_id, round).await?;
        if blocks.is_empty() {
            save_session(&app, &conversation_id, chat.session(), &user_id)?;
            return Ok(());
        }

        let mut results: Vec<(String, String)> = Vec::new();
        let mut parse_errors: Vec<String> = Vec::new();
        let mut executed = 0usize;

        for (call_id, block) in blocks.iter() {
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

            let signature = format!("{}({})", intent.name, intent.args);
            if seen.contains(&signature) {
                results.push((
                    intent.name.clone(),
                    "这次调用与之前完全相同，结果见上文。请换参数，或者直接给出回答。".into(),
                ));
                continue;
            }
            seen.push(signature);

            let call_id = call_id.clone();
            emit_tool(
                &app,
                &stream_id,
                &call_id,
                &intent,
                "running",
                Some("执行中…".to_string()),
                None,
            );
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
            executed += 1;
        }

        if results.is_empty() && !parse_errors.is_empty() {
            prompt = format!(
                "【格式错误】\n{}\n\n请只输出一个合法的 litechat-tool 块，内容是一行 JSON，例如：\n\n```litechat-tool\n{{\"name\":\"read_file\",\"args\":{{\"path\":\"README.md\"}}}}\n```",
                parse_errors.join("\n")
            );
            continue;
        }

        if executed == 0 {
            emit_delta(
                &app,
                &stream_id,
                "\n\n（模型在重复同样的工具调用，先停在这里。可以换个说法让我继续。）",
            );
            save_session(&app, &conversation_id, chat.session(), &user_id)?;
            return Ok(());
        }

        prompt = tools::format_results(&results, MAX_ROUNDS - round - 1);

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

async fn stream_round(
    app: &AppHandle,
    chat: &mut Chat,
    prompt: &str,
    mode: Mode,
    stream_id: &str,
    round: usize,
) -> Result<Vec<(String, String)>, String> {
    let mut filter = ToolFilter::new();
    let mut blocks: Vec<(String, String)> = Vec::new();
    let mut open: Option<(String, bool, usize)> = None;
    let mut seq = 0usize;

    let outcome: Outcome = {
        let mut on_delta = |chunk: &str| {
            for item in filter.push(chunk) {
                match item {
                    Chunk::Text(text) => emit_delta(app, stream_id, &text),
                    Chunk::Opened => {
                        let id = format!("tp_{round}_{seq}");
                        seq += 1;
                        open = Some((id, false, 0));
                    }
                    Chunk::Progress(chars) => {
                        if let Some((id, created, reported)) = open.as_mut() {
                            let name = peek_tool_name(filter.buffered()).unwrap_or_default();
                            if !*created && !name.is_empty() {
                                *created = true;
                                *reported = chars;
                                emit_tool_pending(
                                    app,
                                    stream_id,
                                    id,
                                    &name,
                                    "正在接收工具参数…",
                                );
                            } else if *created && chars >= *reported + 200 {
                                *reported = chars;
                                emit_tool_pending(
                                    app,
                                    stream_id,
                                    id,
                                    &name,
                                    &format!("正在接收工具参数：{chars} 字…"),
                                );
                            }
                        }
                    }
                    Chunk::Block(block) => {
                        let id = open
                            .take()
                            .map(|(id, _, _)| id)
                            .unwrap_or_else(|| format!("tp_{round}_{seq}"));
                        blocks.push((id, block));
                    }
                }
            }
        };

        let reason_app = app.clone();
        let reason_id = stream_id.to_string();
        let mut on_reasoning = move |chunk: &str| {
            let _ = reason_app.emit(
                "chat://reasoning",
                ReasoningPayload {
                    stream_id: reason_id.clone(),
                    text: chunk.to_string(),
                },
            );
        };
        let check_app = app.clone();
        let check_id = stream_id.to_string();
        let should_continue = move || check_app.state::<ActiveStreams>().is_active(&check_id);

        let cite_app = app.clone();
        let cite_id = stream_id.to_string();
        let mut on_citations = move |list: &[sse::Citation]| {
            let _ = cite_app.emit(
                "chat://citations",
                CitationsPayload {
                    stream_id: cite_id.clone(),
                    sources: list.to_vec(),
                },
            );
        };

        chat.send_streaming(
            prompt,
            mode,
            &should_continue,
            &mut on_delta,
            &mut on_reasoning,
            &mut on_citations,
        )
        .await?
    };

    for item in filter.finish() {
        match item {
            Chunk::Text(text) => emit_delta(app, stream_id, &text),
            Chunk::Block(block) => {
                let id = open
                    .take()
                    .map(|(id, _, _)| id)
                    .unwrap_or_else(|| format!("tp_{round}_{seq}"));
                blocks.push((id, block));
            }
            _ => {}
        }
    }

    let _ = outcome.answer_finished;
    Ok(blocks)
}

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

/// 从还没收完的工具块里先看出工具名，好让卡片尽早在界面上出现。
fn peek_tool_name(buffer: &str) -> Option<String> {
    let start = buffer.find("\"name\"")? + "\"name\"".len();
    let rest = &buffer[start..];
    let colon = rest.find(':')?;
    let after = rest[colon + 1..].trim_start();
    let quote = after.find('"')?;
    let tail = &after[quote + 1..];
    let end = tail.find('"')?;
    let name = &tail[..end];
    if name.is_empty() {
        None
    } else {
        Some(name.to_string())
    }
}

/// 工具参数还在流式接收时，先建一张卡片并显示进度。
fn emit_tool_pending(app: &AppHandle, stream_id: &str, id: &str, name: &str, note: &str) {
    let _ = app.emit(
        "chat://tool-call",
        ToolCallPayload {
            stream_id: stream_id.to_string(),
            id: id.to_string(),
            name: name.to_string(),
            server: tools::SERVER.to_string(),
            arguments: String::new(),
            phase: "preparing".into(),
            result: Some(note.to_string()),
            error: None,
        },
    );
}

fn emit_delta(app: &AppHandle, stream_id: &str, text: &str) {    if text.is_empty() {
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

    let attachments = count_attachments(&message.parts);
    if attachments > 0 {
        text.push_str(&format!(
            "\n\n（这条消息还附带了 {attachments} 个文件，你暂时读不到它们的内容；如果用户问起，请让他把关键内容贴成文字。）"
        ));
    }
    Ok(text)
}

// 补课范围：远端最后看到的那条之后；紧跟的助手回复是它自己说的，要跳过。
fn unread_messages<'a>(
    stored: &'a [StoredMessage],
    synced_id: Option<&str>,
    current_id: Option<&str>,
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
    if let Some(current) = current_id {
        items.retain(|item| item.id != current);
    }
    items
}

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

fn catch_up_block(
    app: &AppHandle,
    conversation_id: &str,
    current_id: &str,
    synced_id: Option<&str>,
) -> Result<Option<String>, String> {
    let stored = app.state::<Storage>().messages(conversation_id)?;
    let items = unread_messages(&stored, synced_id, Some(current_id));
    Ok(format_catch_up(&items))
}

/// 切换前给用户看的预估：切到豆包会补发多少。
#[derive(Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CatchUpPreview {
    pub messages: usize,
    pub chars: usize,
    pub omitted: bool,
    pub fresh: bool,
}

fn preview_stats(stored: &[StoredMessage], synced_id: Option<&str>) -> CatchUpPreview {
    let texts: Vec<String> = unread_messages(stored, synced_id, None)
        .iter()
        .map(|item| projection::message_text(&item.parts).trim().to_string())
        .filter(|text| !text.is_empty())
        .collect();
    let total = texts.len();

    let mut kept = 0usize;
    let mut chars = 0usize;
    for text in texts.iter().rev() {
        let len = text.chars().count().min(MAX_CATCH_UP_MESSAGE_CHARS);
        if kept > 0 && (kept >= MAX_CATCH_UP_MESSAGES || chars + len > MAX_CATCH_UP_CHARS) {
            break;
        }
        kept += 1;
        chars += len;
    }

    CatchUpPreview {
        messages: kept,
        chars,
        omitted: kept < total,
        fresh: synced_id.is_none(),
    }
}

#[tauri::command]
pub fn doubao_catch_up_preview(
    app: AppHandle,
    conversation_id: Option<String>,
) -> Result<CatchUpPreview, String> {
    let Some(id) = conversation_id else {
        return Ok(CatchUpPreview {
            messages: 0,
            chars: 0,
            omitted: false,
            fresh: true,
        });
    };
    let storage = app.state::<Storage>();
    let stored = storage.messages(&id)?;
    let synced = storage
        .remote_session(&id)?
        .filter(|session| session.provider == PROVIDER)
        .and_then(|session| session.synced_message_id);
    Ok(preview_stats(&stored, synced.as_deref()))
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
        let stored = vec![
            msg("u1", "user", "一"),
            msg("a1", "assistant", "一回复"),
            msg("u2", "user", "二"),
            msg("a2", "assistant", "二回复"),
            msg("u3", "user", "三"),
        ];
        let items = unread_messages(&stored, Some("u1"), Some("u3"));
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
    fn preview_counts_what_would_be_sent() {
        let stored = vec![
            msg("u1", "user", "一"),
            msg("a1", "assistant", "一回复"),
            msg("u2", "user", "二"),
            msg("a2", "assistant", "二回复"),
        ];

        let fresh = preview_stats(&stored, None);
        assert_eq!(fresh.messages, 4);
        assert!(fresh.fresh);
        assert!(!fresh.omitted);
        assert_eq!(fresh.chars, 1 + 3 + 1 + 3);

        let after_u1 = preview_stats(&stored, Some("u1"));
        assert_eq!(after_u1.messages, 2);
        assert!(!after_u1.fresh);

        let caught_up = preview_stats(&stored, Some("a2"));
        assert_eq!(caught_up.messages, 0);
        assert_eq!(caught_up.chars, 0);
    }

    #[test]
    fn preview_reports_truncation() {
        let count = MAX_CATCH_UP_MESSAGES + 20;
        let stored: Vec<StoredMessage> = (0..count)
            .map(|index| {
                let role = if index % 2 == 0 { "user" } else { "assistant" };
                msg(&format!("m{index}"), role, &format!("第{index}条"))
            })
            .collect();
        let preview = preview_stats(&stored, None);
        assert_eq!(preview.messages, MAX_CATCH_UP_MESSAGES);
        assert!(preview.omitted);
    }

    #[test]
    fn nothing_to_catch_up_when_nothing_happened_meanwhile() {
        let stored = vec![
            msg("u1", "user", "一"),
            msg("a1", "assistant", "一回复"),
            msg("u2", "user", "二"),
        ];
        assert!(unread_messages(&stored, Some("u1"), Some("u2")).is_empty());
    }

    #[test]
    fn fresh_remote_takes_everything_before_current() {
        let stored = vec![
            msg("u1", "user", "一"),
            msg("a1", "assistant", "一回复"),
            msg("u2", "user", "二"),
        ];
        let items = unread_messages(&stored, None, Some("u2"));
        let ids: Vec<&str> = items.iter().map(|item| item.id.as_str()).collect();
        assert_eq!(ids, vec!["u1", "a1"]);
    }

    #[test]
    fn catch_up_keeps_only_the_most_recent_messages() {
        let count = MAX_CATCH_UP_MESSAGES + 20;
        let stored: Vec<StoredMessage> = (0..count)
            .map(|index| {
                let role = if index % 2 == 0 { "user" } else { "assistant" };
                msg(&format!("m{index}"), role, &format!("第{index}条"))
            })
            .collect();
        let items: Vec<&StoredMessage> = stored.iter().collect();
        let block = format_catch_up(&items).unwrap();
        assert!(block.contains("更早的内容已省略"));
        assert!(block.contains(&format!("第{}条", count - 1)), "最近的必须在");
        assert!(!block.contains("第0条"), "最早的该被丢掉");
    }

    #[test]
    fn a_long_conversation_is_carried_over_whole() {
        // 200 条以内的对话应该原样带过去，不能被截
        let stored: Vec<StoredMessage> = (0..120)
            .map(|index| {
                let role = if index % 2 == 0 { "user" } else { "assistant" };
                msg(&format!("m{index}"), role, "短消息")
            })
            .collect();
        let items: Vec<&StoredMessage> = stored.iter().collect();
        let block = format_catch_up(&items).unwrap();
        assert!(!block.contains("更早的内容已省略"));
        assert!(block.contains("第0条") || block.contains("用户：短消息"));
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
    fn capability_note_keeps_native_abilities_alive() {
        assert!(CAPABILITY_NOTE.contains("联网搜索"));
        assert!(CAPABILITY_NOTE.contains("[标题](https://"));
        assert!(!CAPABILITY_NOTE.contains("不要用你自己的联网"));
    }

    #[test]
    fn peeks_tool_name_before_the_block_closes() {
        assert_eq!(
            peek_tool_name(r#"{"name":"write_file","args":{"path":"a""#),
            Some("write_file".into())
        );
        assert_eq!(
            peek_tool_name("{\n  \"args\": {},\n  \"name\" : \"read_file\"\n"),
            Some("read_file".into())
        );
        assert_eq!(peek_tool_name(r#"{"na"#), None);
        assert_eq!(peek_tool_name(r#"{"name":"#), None);
        assert_eq!(peek_tool_name(r#"{"name":"""#), None);
        assert_eq!(peek_tool_name(""), None);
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
                _ => None,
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

        let follow = tools::format_results(
            &[(intent.name.clone(), "1\t# LiteChat".to_string())],
            5,
        );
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
