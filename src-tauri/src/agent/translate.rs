//! 翻译窗口用的文本翻译。

use tauri::AppHandle;

use crate::agent::models::{self, Protocol};
use crate::agent::title::{ask_doubao, ask_openai};

fn language_name(code: &str) -> &str {
    match code {
        "zh-CN" => "简体中文",
        "zh-TW" => "繁体中文",
        "en" => "英语",
        "ja" => "日语",
        "ko" => "韩语",
        "fr" => "法语",
        "de" => "德语",
        "ru" => "俄语",
        "es" => "西班牙语",
        other => other,
    }
}

fn domain_hint(code: &str) -> &str {
    match code {
        "tech" => "这是技术文档，术语按软件工程惯例，保留代码、命令、标识符的原文。",
        "medical" => "这是医学文本，术语按临床惯例，宁可保守也不要臆测。",
        "legal" => "这是法律文本，保持句式的严谨性，不要弱化限定词。",
        "literary" => "这是文学文本，优先保留语气和节奏，不要逐字直译。",
        _ => "这是通用文本。",
    }
}

fn build_prompt(text: &str, source: &str, target: &str, domain: &str, terms: &str) -> String {
    let from = if source == "auto" {
        "自动判断源语言".to_string()
    } else {
        language_name(source).to_string()
    };
    let glossary = if terms.trim().is_empty() {
        String::new()
    } else {
        format!(
            "\n必须严格使用下面的对照关系，不要另起译法：\n{}\n",
            terms.trim()
        )
    };

    format!(
        "把下面的内容翻译成{}（源语言：{}）。{}\n\
         只输出译文本身，不要解释、不要加引号、不要重复原文。\n\
         保留原有的段落划分，段落之间用一个空行隔开。{}\n\
         如果原文只有一个单词，最后另起一行写出这个原文单词的 IPA 音标，用斜杠包住，\
         例如 /ˌserənˈdɪpəti/；是整句或整段时不要写音标行。\n\n{}",
        language_name(target),
        from,
        domain_hint(domain),
        glossary,
        text
    )
}

/// 把模型返回拆成「正文 + 音标」。音标行不符合 `/.../` 的形状就当作正文。
fn split_phonetic(raw: &str) -> (String, Option<String>) {
    let trimmed = raw.trim();
    let Some(last) = trimmed.lines().last() else {
        return (trimmed.to_string(), None);
    };
    let line = last.trim();
    if line.len() >= 3 && line.starts_with('/') && line.ends_with('/') {
        let body = trimmed[..trimmed.len() - last.len()].trim();
        return (body.to_string(), Some(line.to_string()));
    }
    (trimmed.to_string(), None)
}

/// 告诉界面现在用的是哪家大模型。翻译不接独立的翻译 API，
/// 就是借当前协议的那个模型，所以这里如实报出协议和模型名。
#[tauri::command]
pub fn translate_engine(app: AppHandle) -> serde_json::Value {
    match models::protocol(&app) {
        Protocol::Doubao => {
            let config = models::doubao_config(&app);
            let mode = if config.mode == "expert" { "专家" } else { "快速" };
            serde_json::json!({
                "protocol": "doubao",
                "label": format!("豆包 · {mode}"),
            })
        }
        Protocol::OpenAi => {
            let model = models::snapshot(&app)
                .map(|config| config.model)
                .unwrap_or_default();
            let label = if model.is_empty() {
                "OpenAI 协议".to_string()
            } else {
                model
            };
            serde_json::json!({
                "protocol": "openai",
                "label": label,
            })
        }
    }
}

/// 译文 + 可选音标。整句翻译时 phonetic 是 None。
#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TranslateResult {
    pub text: String,
    pub phonetic: Option<String>,
}

/// 走当前会话所用协议的模型。和生成标题共用同一套调用，
/// 所以不需要用户额外配一个翻译引擎。
#[tauri::command]
pub async fn translate_text(
    app: AppHandle,
    text: String,
    source: String,
    target: String,
    domain: String,
    terms: String,
) -> Result<TranslateResult, String> {
    let content = text.trim();
    if content.is_empty() {
        return Err("没有要翻译的内容".into());
    }

    let prompt = build_prompt(content, &source, &target, &domain, &terms);
    let raw = match models::protocol(&app) {
        Protocol::Doubao => ask_doubao(&app, &prompt).await?,
        Protocol::OpenAi => ask_openai(&app, &prompt).await?,
    };

    let trimmed = raw.trim().trim_matches('"').trim();
    if trimmed.is_empty() {
        return Err("模型没有返回内容".into());
    }

    let (body, phonetic) = split_phonetic(trimmed);
    if body.trim().is_empty() {
        return Err("模型没有返回内容".into());
    }
    Ok(TranslateResult {
        text: body,
        phonetic,
    })
}
