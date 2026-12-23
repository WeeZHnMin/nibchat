//! 用当前协议的模型给会话起一个短标题。

use serde_json::json;
use tauri::{AppHandle, Manager};

use crate::agent::doubao::body::Mode;
use crate::agent::doubao::client::Chat;
use crate::agent::models;
use crate::app::storage::{Storage, StoredMessage};

/// 标题最多这么长，超了硬截。
const MAX_CHARS: usize = 18;
/// 喂给模型的对话摘要上限，避免把整段历史都发过去。
const MAX_DIGEST_CHARS: usize = 1200;

const PROMPT_HEAD: &str = "下面是一段对话记录。请用不超过 12 个汉字给它起一个标题，\
只输出标题本身，不要引号、不要句号、不要解释。\n\n";

fn part_text(part: &serde_json::Value) -> String {
    if part.get("type").and_then(|v| v.as_str()) != Some("markdown")
        && part.get("type").and_then(|v| v.as_str()) != Some("text")
    {
        return String::new();
    }
    part.get("text")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .to_string()
}

fn digest(messages: &[StoredMessage]) -> String {
    let mut out = String::new();
    for message in messages {
        let parts = message.parts.as_array().cloned().unwrap_or_default();
        let text = parts
            .iter()
            .map(part_text)
            .filter(|t| !t.is_empty())
            .collect::<Vec<_>>()
            .join(" ");
        if text.is_empty() {
            continue;
        }
        let role = if message.role == "user" { "用户" } else { "助手" };
        out.push_str(role);
        out.push('：');
        out.push_str(&text);
        out.push('\n');
        if out.chars().count() > MAX_DIGEST_CHARS {
            break;
        }
    }
    out
}

/// 模型经常带着引号、书名号，或者多写一句「标题：xxx」，这里统一收拾掉。
fn clean(raw: &str) -> String {
    let line = raw
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or("");
    let stripped = line
        .trim_start_matches(|c: char| c == '#' || c.is_whitespace())
        .trim_start_matches("标题：")
        .trim_start_matches("标题:")
        .trim_matches(|c: char| {
            matches!(
                c,
                '"' | '\'' | '`' | '「' | '」' | '『' | '』' | '《' | '》' | '“' | '”' | '。' | '.'
            )
        })
        .trim();
    stripped.chars().take(MAX_CHARS).collect()
}

pub(crate) async fn ask_doubao(app: &AppHandle, prompt: &str) -> Result<String, String> {
    // 单开一个 Chat，不碰用户当前那段会话。代价是豆包那边会多出一条独立对话。
    let mut chat = Chat::open_from_app(app)?;
    let outcome = chat.send(prompt, Mode::Fast).await?;
    Ok(outcome.text)
}

pub(crate) async fn ask_openai(app: &AppHandle, prompt: &str) -> Result<String, String> {
    ask_openai_with_model(app, prompt, None).await
}

/// 允许调用方临时指定模型名（翻译页有自己的模型选择）。
pub(crate) async fn ask_openai_with_model(
    app: &AppHandle,
    prompt: &str,
    model: Option<&str>,
) -> Result<String, String> {
    ask_openai_full(app, prompt, model, None).await
}

/// 在它基础上再加思考强度覆盖。
pub(crate) async fn ask_openai_full(
    app: &AppHandle,
    prompt: &str,
    model: Option<&str>,
    effort: Option<&str>,
) -> Result<String, String> {
    let config = models::snapshot(app)?;
    if config.api_key.is_empty() {
        return Err("还没配置 API Key".into());
    }
    crate::agent::doubao::util::install_crypto_provider();

    let mut body = json!({
        "model": model.unwrap_or(&config.model),
        "messages": [{ "role": "user", "content": prompt }],
        "stream": false,
        // 不设 max_tokens：deepseek-v4.1-flash 这类模型会先花额度推理，
        // 卡小了 content 直接是空串。正文本来就只有一行，不用管上限。
    });
    let effort = effort.unwrap_or(&config.reasoning_effort);
    if !effort.is_empty() && effort != "off" {
        body["reasoning_effort"] = json!(effort);
    }
    let response = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(30))
        .build()
        .map_err(|error| error.to_string())?
        .post(format!("{}/chat/completions", config.base_url.trim_end_matches('/')))
        .bearer_auth(&config.api_key)
        .json(&body)
        .send()
        .await
        .map_err(|error| format!("请求失败：{error}"))?;

    if !response.status().is_success() {
        let status = response.status();
        let detail = response.text().await.unwrap_or_default();
        return Err(format!("接口返回 {status}：{}", detail.chars().take(200).collect::<String>()));
    }
    let value: serde_json::Value = response.json().await.map_err(|error| error.to_string())?;
    let text = value["choices"][0]["message"]["content"]
        .as_str()
        .unwrap_or("")
        .to_string();
    Ok(text)
}

/// 生成标题并落库。失败时返回错误，调用方自行决定要不要提示用户。
pub async fn generate(app: &AppHandle, conversation_id: &str) -> Result<String, String> {
    let stored = {
        let storage = app.state::<Storage>();
        storage.messages(conversation_id)?
    };
    let content = digest(&stored);
    if content.is_empty() {
        return Err("会话里没有可用来起标题的内容".into());
    }

    let protocol = app
        .state::<Storage>()
        .conversation_provider(conversation_id)?
        .map(|(protocol, _)| protocol)
        .unwrap_or_else(|| "openai".to_string());

    let prompt = format!("{PROMPT_HEAD}{content}");
    let raw = if matches!(protocol.as_str(), "doubao" | "doubao_work") {
        ask_doubao(app, &prompt).await?
    } else {
        ask_openai(app, &prompt).await?
    };

    let title = clean(&raw);
    if title.is_empty() {
        return Err("模型没有返回可用的标题".into());
    }
    app.state::<Storage>()
        .set_conversation_title(conversation_id, &title)?;
    Ok(title)
}

#[tauri::command]
pub async fn generate_conversation_title(
    app: AppHandle,
    conversation_id: String,
) -> Result<String, String> {
    generate(&app, &conversation_id).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn book_title_marks_are_stripped() {
        assert_eq!(clean("「如何配置虚拟环境」"), "如何配置虚拟环境");
        assert_eq!(clean("《猫猫头像的来历》"), "猫猫头像的来历");
    }

    #[test]
    fn label_prefix_is_stripped() {
        assert_eq!(clean("标题：猫猫头像"), "猫猫头像");
        assert_eq!(clean("标题: 猫猫头像"), "猫猫头像");
    }

    #[test]
    fn hash_and_blank_lines_are_skipped() {
        assert_eq!(clean("# 会话标题\n正文"), "会话标题");
        assert_eq!(clean("\n\n  实际标题  \n"), "实际标题");
    }

    #[test]
    fn empty_input_gives_empty_string() {
        assert_eq!(clean(""), "");
        assert_eq!(clean("   \n  \n"), "");
    }

    #[test]
    fn overly_long_title_is_cut_to_max() {
        let long = "字".repeat(50);
        assert_eq!(clean(&long).chars().count(), MAX_CHARS);
    }

    fn msg(role: &str, parts: serde_json::Value) -> StoredMessage {
        StoredMessage {
            id: "m".into(),
            conversation_id: "c".into(),
            role: role.into(),
            parts,
            created_at: 0,
        }
    }

    fn text_part(text: &str) -> serde_json::Value {
        serde_json::json!({ "type": "text", "text": text })
    }

    #[test]
    fn digest_labels_each_side() {
        let out = digest(&[
            msg("user", serde_json::json!([text_part("你好")])),
            msg("assistant", serde_json::json!([text_part("你好，有什么可以帮你的")])),
        ]);
        assert!(out.contains("用户：你好"));
        assert!(out.contains("助手：你好，有什么可以帮你的"));
    }

    #[test]
    fn non_text_parts_are_skipped_not_turned_into_blank_lines() {
        let out = digest(&[
            msg("user", serde_json::json!([{ "type": "image", "data": "xxx" }])),
            msg("user", serde_json::json!([text_part("真正的问题")])),
        ]);
        assert!(!out.contains("用户：\n"), "纯图片消息不该产生空角色行");
        assert!(out.contains("用户：真正的问题"));
    }

    #[test]
    fn blank_text_is_dropped() {
        let out = digest(&[
            msg("user", serde_json::json!([text_part("   ")])),
            msg("assistant", serde_json::json!([text_part("有内容")])),
        ]);
        assert!(!out.contains("用户：\n"));
        assert!(out.contains("助手：有内容"));
    }

    #[test]
    fn digest_stops_once_it_exceeds_the_budget() {
        // 一条就超过 1200 字符，循环应当在第一条之后停下。
        let big = "字".repeat(MAX_DIGEST_CHARS + 10);
        let out = digest(&[
            msg("user", serde_json::json!([text_part(&big)])),
            msg("assistant", serde_json::json!([text_part("不该出现")])),
        ]);
        assert!(!out.contains("不该出现"), "超预算后要停下，别把整段历史都拼上");
    }

    #[test]
    fn multiple_text_parts_in_one_message_are_joined() {
        let out = digest(&[msg(
            "user",
            serde_json::json!([text_part("第一段"), text_part("第二段")]),
        )]);
        assert!(out.contains("用户：第一段 第二段"));
    }
}
