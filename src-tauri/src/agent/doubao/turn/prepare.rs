//! 附件收集与「补发历史」的准备工作。
//!
//! 豆包把上下文存在服务端，切换会话时需要把没读完的消息补进去；附件则要
//! 先读成字节再交给上传链路。这两件事都在真正发请求之前完成。

use tauri::{AppHandle, Manager};

use super::super::tools;
use super::super::upload::Attachment;
use super::{
    PROVIDER, MAX_ATTACHMENT_BYTES, MAX_CATCH_UP_CHARS, MAX_CATCH_UP_MESSAGE_CHARS, MAX_CATCH_UP_MESSAGES,
};
use crate::agent::projection;
use crate::app::storage::{Storage, StoredMessage};

/// 图片取 parts 里的 base64；文件读磁盘（`path` 相对工作目录）；文件夹跳过
/// （豆包不能上传目录，由调用方在正文里说明）。
pub(super) fn collect_attachments(app: &AppHandle, parts: &serde_json::Value) -> Vec<Attachment> {
    use base64::Engine;

    let root = crate::app::paths::workspace(app);
    let mut out: Vec<Attachment> = Vec::new();
    let Some(items) = parts.as_array() else {
        return out;
    };

    for part in items {
        match part.get("type").and_then(|value| value.as_str()) {
            Some("image") => {
                let Some(data) = part.get("data").and_then(|value| value.as_str()) else {
                    continue;
                };
                let mime = part
                    .get("mime")
                    .and_then(|value| value.as_str())
                    .unwrap_or("image/png");
                // mime 的 subtype 基本就是扩展名，唯独 jpeg 要写成 jpg。
                let extension = match mime.rsplit('/').next().unwrap_or("") {
                    "jpeg" => "jpg",
                    "" => "png",
                    other => other,
                };
                let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(data) else {
                    continue;
                };
                if bytes.is_empty() || bytes.len() as u64 > MAX_ATTACHMENT_BYTES {
                    continue;
                }
                let name = part
                    .get("name")
                    .and_then(|value| value.as_str())
                    .map(str::to_string)
                    .unwrap_or_else(|| format!("image-{}.{extension}", out.len() + 1));
                out.push(Attachment { name, bytes });
            }
            Some("file") => {
                if part.get("tooLarge").and_then(|value| value.as_bool()) == Some(true) {
                    continue;
                }
                let Some(path) = part.get("path").and_then(|value| value.as_str()) else {
                    continue;
                };
                let Ok(target) = crate::tools::mcp::files::resolve(&root, path) else {
                    continue;
                };
                if !target.is_file() {
                    continue;
                }
                if let Ok(meta) = std::fs::metadata(&target) {
                    if meta.len() > MAX_ATTACHMENT_BYTES {
                        continue;
                    }
                }
                let Ok(bytes) = std::fs::read(&target) else {
                    continue;
                };
                if bytes.is_empty() {
                    continue;
                }
                let name = part
                    .get("name")
                    .and_then(|value| value.as_str())
                    .map(str::to_string)
                    .or_else(|| {
                        target
                            .file_name()
                            .map(|name| name.to_string_lossy().to_string())
                    })
                    .unwrap_or_else(|| "attachment".to_string());
                out.push(Attachment { name, bytes });
            }
            _ => {}
        }
    }

    out
}

// 补课范围：远端最后看到的那条之后；紧跟的助手回复是它自己说的，要跳过。
/// 远端接下来还该补哪些本地消息。和 `format_catch_up` 用同一条规则。
pub(super) fn unread_messages<'a>(
    stored: &'a [StoredMessage],
    synced_id: Option<&str>,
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
    items
}

pub(super) fn format_catch_up(items: &[&StoredMessage]) -> Option<String> {
    let mut lines: Vec<(String, String)> = Vec::new();
    for item in items {
        // 用 user_content：正文 + 附件说明（含路径）。只用 message_text 会把附件整个丢掉，
        // 导致从 OpenAI 切回豆包时，豆包不知道历史里有过什么文件。
        let text = if item.role == "user" {
            projection::user_content(&item.parts)
        } else {
            projection::message_text(&item.parts)
        };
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

pub(super) fn catch_up_block(
    app: &AppHandle,
    conversation_id: &str,
    current_id: &str,
    synced_id: Option<&str>,
) -> Result<Option<String>, String> {
    let stored = app.state::<Storage>().messages(conversation_id)?;
    // 当前这条用户消息紧接着会单独发出去，所以不放进补课包。
    let items: Vec<&StoredMessage> = unread_messages(&stored, synced_id)
        .into_iter()
        .filter(|item| item.id != current_id)
        .collect();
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

/// 下一步实际会补发什么：和 `format_catch_up` 用同一条规则，
/// 否则用户看到的数字和真正发出去的内容会对不上。
pub(super) fn preview_stats(stored: &[StoredMessage], synced_id: Option<&str>, fresh: bool) -> CatchUpPreview {
    // 这里不剔除当前消息：预览统计"从现在起的全部",而计算发生在发送之前。
    let items = unread_messages(stored, synced_id);
    let texts: Vec<String> = items
        .iter()
        .map(|item| {
            // 和 format_catch_up 用同一份投影，否则预览字数与实际补发内容对不上。
            let text = if item.role == "user" {
                projection::user_content(&item.parts)
            } else {
                projection::message_text(&item.parts)
            };
            text.trim().to_string()
        })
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
        fresh,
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
    // 只要远端会话曾经建立过，就不是"全新"——哪怕当前流被停止、
    // 所以还停在"远端已看到上一条"的状态，用户看到的也该是"还差多少"。
    let session = storage
        .remote_session(&id)?
        .filter(|session| session.provider == PROVIDER);
    let fresh = session
        .as_ref()
        .map(|item| item.remote_id.is_empty())
        .unwrap_or(true);
    let synced = session.and_then(|item| item.synced_message_id);
    Ok(preview_stats(&stored, synced.as_deref(), fresh))
}
