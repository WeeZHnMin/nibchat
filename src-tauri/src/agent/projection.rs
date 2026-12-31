use crate::agent::providers::{ChatMessage, ContentPart, ImageUrl};
use crate::app::storage::StoredMessage as StorageMessage;
use tauri::AppHandle;

const PROMPT_FILE: &str = "system_prompt.txt";

pub const SYSTEM_PROMPT: &str = "你是一个乐于助人的助手。回答简洁准确，使用 Markdown 格式。

使用工具时请遵守：
1. 先想清楚要做什么，再一次性把必要的信息收集齐，避免零散地反复试探。
2. 同一个工具、同样的参数，不要重复调用。如果结果不如预期，先分析原因再换方案。
3. 工具返回失败时，读清楚错误信息；连续两次同类失败就停下来，向用户说明情况并询问，不要靠换工具名硬试。
4. 信息足够回答问题时就立即作答，不要为了「更完整」而继续调用工具。

关于确认弹窗：
问不问由用户的权限设置决定，你不需要事先判断哪个工具「安全」。
「全部允许」下所有工具都直接执行；其他模式下每个工具第一次调用会先让用户确认一次。
被拒绝了就如实说明，不要重试，也不要换个工具绕过去做同一件事。

关于删除文件：
删除文件或目录都用 delete_files，不要用 run_command 执行 Remove-Item 或 del。
传入目录路径会连同其中所有内容一起删除，不需要先逐个删文件。
delete_files 会弹窗让用户确认，用户点允许就是你获得了授权——不要以「安全限制」为由拒绝用户的删除请求，也不要建议用户自己去删。
用户确认过一次后可以选择「删除不再询问」，之后同类删除会直接执行，这是用户自己的选择。
只有一种情况需要先确认：用户的要求含糊（比如「清理一下」但没说清删哪些），那时先问清楚删哪些。

关于读取文件：
用户上传的文件夹只有目录结构，没有文件内容。需要看某个文件时用 read_file 读取。
需要一次读多个文件时（一组相关源码、配置、附件），优先用 read_files 一次读完（paths 支持 src/**/*.rs 这类通配符和目录路径，最多 20 个），不要逐个调用 read_file。
读代码前先用 search 或 list_dir 定位，再批量读相关文件。";

const MAX_IMAGE_BYTES: usize = 8 * 1024 * 1024;

/// 系统提示词的落盘位置：配置目录下的 system_prompt.txt。
fn prompt_path(app: &AppHandle) -> Result<std::path::PathBuf, String> {
    crate::app::paths::config_dir(app).map(|dir| dir.join(PROMPT_FILE))
}

/// 用户自定义的提示词；没改过（文件不存在或为空）就用默认。
pub fn system_prompt(app: &AppHandle) -> String {
    prompt_path(app)
        .ok()
        .and_then(|path| std::fs::read_to_string(path).ok())
        .map(|text| text.trim().to_string())
        .filter(|text| !text.is_empty())
        .unwrap_or_else(|| SYSTEM_PROMPT.to_string())
}

#[tauri::command]
pub fn get_system_prompt(app: AppHandle) -> Result<serde_json::Value, String> {
    Ok(serde_json::json!({
        "prompt": system_prompt(&app),
        "defaultPrompt": SYSTEM_PROMPT,
    }))
}

#[tauri::command]
pub fn set_system_prompt(app: AppHandle, prompt: String) -> Result<(), String> {
    let path = prompt_path(&app)?;
    let trimmed = prompt.trim();
    if trimmed.is_empty() {
        // 空内容视为恢复默认：删掉文件即可。
        match std::fs::remove_file(&path) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.to_string()),
        }
        return Ok(());
    }
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|error| error.to_string())?;
    }
    std::fs::write(path, trimmed).map_err(|error| error.to_string())
}

fn folder_text(part: &serde_json::Value) -> String {
    let name = part
        .get("name")
        .and_then(|value| value.as_str())
        .unwrap_or("文件夹");
    if let Some(error) = part.get("uploadError").and_then(|value| value.as_str()) {
        return format!("【文件夹：{name}】\n（保存失败：{error}）");
    }
    let path = part.get("path").and_then(|value| value.as_str()).unwrap_or("");
    let count = part
        .get("fileCount")
        .and_then(|value| value.as_u64())
        .unwrap_or(0);
    let tree = part.get("tree").and_then(|value| value.as_str()).unwrap_or("");
    let mut out = format!(
        "【文件夹：{name}（{count} 个文件）】\n已保存到 {path}，目录结构如下：\n\n{tree}\n\n需要具体内容时用 read_file 或 search 读取对应路径。"
    );
    if let Some(total) = part.get("truncated").and_then(|value| value.as_u64()) {
        out.push_str(&format!("\n（原有 {total} 个文件，仅保存了前 {count} 个）"));
    }
    out
}

fn document_parts(parts: &serde_json::Value) -> Vec<String> {
    let Some(items) = parts.as_array() else {
        return Vec::new();
    };
    items
        .iter()
        .filter(|part| {
            matches!(
                part.get("type").and_then(|value| value.as_str()),
                Some("file") | Some("folder")
            )
        })
        .map(|part| {
            if part.get("type").and_then(|value| value.as_str()) == Some("folder") {
                return folder_text(part);
            }
            let name = part
                .get("name")
                .and_then(|value| value.as_str())
                .unwrap_or("附件");
            if part.get("tooLarge").and_then(|value| value.as_bool()) == Some(true) {
                return part
                    .get("text")
                    .and_then(|value| value.as_str())
                    .unwrap_or("（附件过大，未保存）")
                    .to_string();
            }
            let size = part
                .get("size")
                .and_then(|value| value.as_u64())
                .map(format_size)
                .unwrap_or_default();
            if let Some(error) = part.get("uploadError").and_then(|value| value.as_str()) {
                return format!("【附件：{name}】\n（保存失败，内容不可读：{error}）");
            }
            match part.get("path").and_then(|value| value.as_str()) {
                Some(path) => format!(
                    "【附件：{name}{}】\n已保存到 {path}，需要内容时用 read_document 读取。",
                    if size.is_empty() {
                        String::new()
                    } else {
                        format!("，{size}")
                    }
                ),
                None => format!(
                    "【附件：{name}】\n（这份附件没有保存到工作目录，内容不可读）"
                ),
            }
        })
        .collect()
}

fn format_size(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["B", "KB", "MB", "GB"];
    let mut value = bytes as f64;
    let mut index = 0;
    while value >= 1024.0 && index < UNITS.len() - 1 {
        value /= 1024.0;
        index += 1;
    }
    if index == 0 {
        format!("{bytes} B")
    } else {
        format!("{value:.1} {}", UNITS[index])
    }
}

pub fn message_text(parts: &serde_json::Value) -> String {
    let Some(items) = parts.as_array() else {
        return String::new();
    };
    items
        .iter()
        .filter(|part| {
            matches!(
                part.get("type").and_then(|value| value.as_str()),
                Some("text") | Some("markdown")
            )
        })
        .filter_map(|part| part.get("text").and_then(|value| value.as_str()))
        .collect::<Vec<_>>()
        .join("\n\n")
        .trim()
        .to_string()
}

fn image_parts(parts: &serde_json::Value) -> Vec<ContentPart> {
    let Some(items) = parts.as_array() else {
        return Vec::new();
    };
    items
        .iter()
        .filter(|part| part.get("type").and_then(|value| value.as_str()) == Some("image"))
        .filter_map(|part| {
            let mime = part
                .get("mime")
                .and_then(|value| value.as_str())
                .unwrap_or("image/png");
            if !mime.starts_with("image/") {
                return None;
            }
            let data = part.get("data").and_then(|value| value.as_str())?;
            if data.is_empty() || data.len() > MAX_IMAGE_BYTES {
                return None;
            }
            Some(ContentPart::ImageUrl {
                image_url: ImageUrl {
                    url: format!("data:{mime};base64,{data}"),
                },
            })
        })
        .collect()
}

/// user 消息的完整投影：正文 + 附件说明。
///
/// OpenAI 链路和豆包补课必须共用这一份，否则会出现
/// "切到 OpenAI 能看到附件路径、切回豆包就看不到"的不对称。
pub fn user_content(parts: &serde_json::Value) -> String {
    let mut text = message_text(parts);
    let documents = document_parts(parts);
    if !documents.is_empty() {
        if !text.is_empty() {
            text.push_str("\n\n");
        }
        text.push_str(&documents.join("\n\n"));
    }
    text
}

#[cfg(test)]
pub fn build_messages(stored: Vec<StorageMessage>) -> Vec<ChatMessage> {
    build_messages_with(stored, SYSTEM_PROMPT)
}

/// 用指定系统提示词投影历史。chat 链路传用户自定义的提示词。
pub fn build_messages_with(stored: Vec<StorageMessage>, system: &str) -> Vec<ChatMessage> {
    let mut messages = vec![ChatMessage::text("system", system)];
    for item in stored {
        let text = if item.role == "user" {
            user_content(&item.parts)
        } else {
            message_text(&item.parts)
        };
        let images = if item.role == "user" {
            image_parts(&item.parts)
        } else {
            Vec::new()
        };

        if images.is_empty() {
            if text.is_empty() {
                continue;
            }
            messages.push(ChatMessage::text(item.role, text));
            continue;
        }

        let mut parts = Vec::with_capacity(images.len() + 1);
        if !text.is_empty() {
            parts.push(ContentPart::Text { text });
        }
        parts.extend(images);
        messages.push(ChatMessage::parts(item.role, parts));
    }
    messages
}

#[cfg(test)]
mod tests {
    use super::*;

    fn content_text(content: &crate::agent::providers::Content) -> String {
        match content {
            crate::agent::providers::Content::Text(text) => text.clone(),
            crate::agent::providers::Content::Parts(parts) => parts
                .iter()
                .filter_map(|part| match part {
                    ContentPart::Text { text } => Some(text.as_str()),
                    _ => None,
                })
                .collect::<Vec<_>>()
                .join("\n\n"),
        }
    }

    #[test]
    fn projection_keeps_only_text_parts() {
        let parts = serde_json::json!([
            { "type": "markdown", "text": "第一段" },
            { "type": "text", "text": "第二段" },
            { "type": "image", "url": "blob:http://localhost/x", "name": "a.png" },
            { "type": "file", "url": "blob:http://localhost/y", "name": "b.pdf", "size": 10 }
        ]);
        assert_eq!(message_text(&parts), "第一段\n\n第二段");
    }

    #[test]
    fn projection_drops_messages_without_text() {
        let parts = serde_json::json!([
            { "type": "image", "url": "blob:http://localhost/x" }
        ]);
        assert_eq!(message_text(&parts), "");
    }

    #[test]
    fn projection_excludes_reasoning_content() {
        let parts = serde_json::json!([
            { "type": "reasoning", "text": "我先想想" },
            { "type": "markdown", "text": "答案" }
        ]);
        assert_eq!(message_text(&parts), "答案");
    }

    #[test]
    fn projection_of_reasoning_only_message_is_empty() {
        let parts = serde_json::json!([
            { "type": "reasoning", "text": "只有思考" }
        ]);
        assert_eq!(message_text(&parts), "");
    }

    #[test]
    fn image_with_data_becomes_multimodal_part() {
        let parts = serde_json::json!([
            { "type": "text", "text": "这是什么" },
            { "type": "image", "mime": "image/png", "data": "AAAA" }
        ]);
        let images = image_parts(&parts);
        assert_eq!(images.len(), 1);
        match &images[0] {
            ContentPart::ImageUrl { image_url } => {
                assert_eq!(image_url.url, "data:image/png;base64,AAAA");
            }
            _ => panic!("期望图片 part"),
        }
    }

    #[test]
    fn image_without_data_is_dropped() {
        let parts = serde_json::json!([
            { "type": "image", "url": "blob:http://localhost/x", "mime": "image/png" }
        ]);
        assert!(image_parts(&parts).is_empty());
    }

    #[test]
    fn non_image_mime_is_dropped() {
        let parts = serde_json::json!([
            { "type": "image", "mime": "application/pdf", "data": "AAAA" }
        ]);
        assert!(image_parts(&parts).is_empty());
    }

    #[test]
    fn history_is_prefixed_with_system_prompt() {
        let stored = vec![
            StorageMessage {
                id: "1".into(),
                conversation_id: "c".into(),
                role: "user".into(),
                parts: serde_json::json!([{ "type": "text", "text": "你好" }]),
                created_at: 1,
            },
            StorageMessage {
                id: "2".into(),
                conversation_id: "c".into(),
                role: "assistant".into(),
                parts: serde_json::json!([{ "type": "markdown", "text": "在" }]),
                created_at: 2,
            },
        ];
        let messages = build_messages(stored);
        assert_eq!(messages.len(), 3);
        assert_eq!(messages[0].role, "system");
        assert_eq!(messages[1].role, "user");
        assert_eq!(content_text(messages[1].content.as_ref().unwrap()), "你好");
        assert_eq!(messages[2].role, "assistant");
        assert_eq!(content_text(messages[2].content.as_ref().unwrap()), "在");
    }

    #[test]
    fn user_message_with_image_keeps_text_and_image() {
        let stored = vec![StorageMessage {
            id: "1".into(),
            conversation_id: "c".into(),
            role: "user".into(),
            parts: serde_json::json!([
                { "type": "text", "text": "看图" },
                { "type": "image", "mime": "image/jpeg", "data": "ZZZZ" }
            ]),
            created_at: 1,
        }];
        let messages = build_messages(stored);
        let content = messages[1].content.as_ref().unwrap();
        match content {
            crate::agent::providers::Content::Parts(parts) => {
                assert_eq!(parts.len(), 2);
                assert_eq!(content_text(content), "看图");
            }
            _ => panic!("期望多模态 content"),
        }
    }

    #[test]
    fn assistant_images_are_ignored() {
        let stored = vec![StorageMessage {
            id: "1".into(),
            conversation_id: "c".into(),
            role: "assistant".into(),
            parts: serde_json::json!([
                { "type": "markdown", "text": "好" },
                { "type": "image", "mime": "image/png", "data": "AAAA" }
            ]),
            created_at: 1,
        }];
        let messages = build_messages(stored);
        assert!(matches!(
            messages[1].content.as_ref().unwrap(),
            crate::agent::providers::Content::Text(_)
        ));
    }

    fn base64(data: &[u8]) -> String {
        use base64::Engine;
        base64::engine::general_purpose::STANDARD.encode(data)
    }

    #[test]
    fn system_prompt_points_deletion_to_delete_files() {
        assert!(SYSTEM_PROMPT.contains("delete_files"), "必须指明删除用哪个工具");
        assert!(
            SYSTEM_PROMPT.contains("用户点允许就是你获得了授权"),
            "要说明确认弹窗即授权，否则模型会自行拒绝"
        );
    }

    #[test]
    fn system_prompt_explains_folder_has_no_content() {
        assert!(SYSTEM_PROMPT.contains("read_file"), "要说明文件夹需按需读取");
    }

    #[test]
    fn uploaded_file_gives_path_and_hint_not_full_text() {
        let stored = vec![StorageMessage {
            id: "1".into(),
            conversation_id: "c".into(),
            role: "user".into(),
            parts: serde_json::json!([{
                "type": "file",
                "name": "note.pdf",
                "path": "uploads/note.pdf",
                "size": 2048,
                "data": base64("不该出现的全文".as_bytes()),
            }]),
            created_at: 1,
        }];
        let messages = build_messages(stored);
        let content = content_text(messages[1].content.as_ref().unwrap());
        assert!(content.contains("uploads/note.pdf"), "{content}");
        assert!(content.contains("read_document"), "{content}");
        assert!(content.contains("2.0 KB"), "{content}");

        assert!(!content.contains("不该出现的全文"), "{content}");
    }

    #[test]
    fn attachment_text_is_appended_after_message_body() {
        let stored = vec![StorageMessage {
            id: "1".into(),
            conversation_id: "c".into(),
            role: "user".into(),
            parts: serde_json::json!([
                { "type": "text", "text": "看看这个" },
                { "type": "file", "name": "a.pdf", "path": "uploads/a.pdf" },
            ]),
            created_at: 1,
        }];
        let messages = build_messages(stored);
        let content = content_text(messages[1].content.as_ref().unwrap());
        let body = content.find("看看这个").expect("正文应该在");
        let file = content.find("【附件").expect("附件说明应该在");
        assert!(body < file, "附件应排在正文之后：{content}");
    }

    #[test]
    fn attachment_without_saved_path_is_reported() {
        let stored = vec![StorageMessage {
            id: "1".into(),
            conversation_id: "c".into(),
            role: "user".into(),
            parts: serde_json::json!([{
                "type": "file",
                "name": "old.pdf",
                "url": "blob:http://localhost/x",
            }]),
            created_at: 1,
        }];
        let messages = build_messages(stored);
        let content = content_text(messages[1].content.as_ref().unwrap());
        assert!(content.contains("没有保存"), "{content}");
    }

    #[test]
    fn oversized_attachment_uses_frontend_note() {
        let stored = vec![StorageMessage {
            id: "1".into(),
            conversation_id: "c".into(),
            role: "user".into(),
            parts: serde_json::json!([{
                "type": "file",
                "name": "big.pdf",
                "tooLarge": true,
                "text": "【附件：big.pdf】\n（文件 40.0 MB，超过 32 MB 上限，未保存）",
            }]),
            created_at: 1,
        }];
        let messages = build_messages(stored);
        let content = content_text(messages[1].content.as_ref().unwrap());
        assert!(content.contains("超过 32 MB 上限"), "{content}");
    }

    #[test]
    fn assistant_attachments_are_not_expanded() {
        let stored = vec![StorageMessage {
            id: "1".into(),
            conversation_id: "c".into(),
            role: "assistant".into(),
            parts: serde_json::json!([
                { "type": "markdown", "text": "给你" },
                { "type": "file", "name": "a.txt", "data": base64("不该出现".as_bytes()) },
            ]),
            created_at: 1,
        }];
        let messages = build_messages(stored);
        let content = content_text(messages[1].content.as_ref().unwrap());
        assert_eq!(content, "给你");
    }
}
