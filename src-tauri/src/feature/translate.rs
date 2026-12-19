//! 翻译：文本、图片、混合输入，借当前协议的模型完成。

use tauri::AppHandle;

use crate::agent::models::{self, Protocol};
// ask_doubao 现在只被暂时停用的 ask_doubao_images 用到。
#[allow(unused_imports)]
use crate::feature::title::ask_doubao;
use crate::feature::translate_config;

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

const MAX_ALTERNATIVES: usize = 3;

/// 只有单个词或很短的词组才给备选译法；长句/段落不给备选，避免把输出撑乱。
fn allows_alternatives(text: &str) -> bool {
    let trimmed = text.trim();
    if trimmed.is_empty() || trimmed.contains('\n') {
        return false;
    }
    if trimmed.chars().any(|c| "。！？.!?；;，,、".contains(c)) {
        return false;
    }
    let words = trimmed.split_whitespace().count();
    let chars = trimmed.chars().count();
    if chars <= 12 {
        return true;
    }
    if words <= 2 && chars <= 30 {
        return true;
    }
    false
}

/// 只有译文是英语（即目标是英语）且原文是单个词/短词组时才要 IPA 音标；
/// 中译英要英文译文的 IPA，英译中中文译文没有 IPA，不需要。
fn wants_phonetic(text: &str, target: &str) -> bool {
    if target != "en" {
        return false;
    }
    let trimmed = text.trim();
    if trimmed.is_empty() || trimmed.contains('\n') {
        return false;
    }
    if trimmed.chars().any(|c| "。！？.!?；;，,、".contains(c)) {
        return false;
    }
    let words = trimmed.split_whitespace().count();
    let chars = trimmed.chars().count();
    words <= 3 && chars <= 24
}

fn build_prompt(text: &str, source: &str, target: &str, domain: &str) -> String {
    let from = if source == "auto" {
        "自动判断源语言".to_string()
    } else {
        language_name(source).to_string()
    };

    let mut instructions = String::new();
    if wants_phonetic(text, target) {
        instructions.push_str(
            "如果原文是单个词或很短的词组，最后另起一行写出译文的 IPA 音标，用斜杠包住，\
             例如 /ˌserənˈdɪpəti/；是整句或整段时不要写音标行。\n",
        );
    }
    if allows_alternatives(text) {
        instructions.push_str(
            "如果有其他可取的译法（最多 3 条），在译文之后另起行，每条以「备选：」开头；\
             没有合适的备选就不要写备选行。\n",
        );
    }
    instructions.push_str(
        "如果有必要说明用词或歧义（可选，最多一句），在最后另起一行以「说明：」开头；\
         不需要说明就省略这一行。\n",
    );

    format!(
        "把下面的内容翻译成{}（源语言：{}）。{}\n\
         只输出译文本身，不要解释、不要加引号、不要重复原文。\n\
         保留原有的段落划分，段落之间用一个空行隔开。\n{}\n{}",
        language_name(target),
        from,
        domain_hint(domain),
        instructions,
        text
    )
}

/// 把模型返回拆成「正文 + 音标 + 备选 + 说明」。
/// 「备选：」「说明：」前缀行和单独成行的 `/.../` 音标行会被摘出来，其余行拼回正文。
fn parse_result(raw: &str) -> (String, Option<String>, Vec<String>, Option<String>) {
    let mut body_lines: Vec<&str> = Vec::new();
    let mut phonetic: Option<String> = None;
    let mut alternatives: Vec<String> = Vec::new();
    let mut notes: Option<String> = None;

    for line in raw.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed
            .strip_prefix("备选：")
            .or_else(|| trimmed.strip_prefix("备选:"))
        {
            let value = rest.trim();
            if !value.is_empty() && alternatives.len() < MAX_ALTERNATIVES {
                alternatives.push(value.to_string());
            }
            continue;
        }
        if let Some(rest) = trimmed
            .strip_prefix("说明：")
            .or_else(|| trimmed.strip_prefix("说明:"))
        {
            let value = rest.trim();
            if !value.is_empty() {
                notes = Some(value.to_string());
            }
            continue;
        }
        if phonetic.is_none()
            && trimmed.len() >= 3
            && trimmed.starts_with('/')
            && trimmed.ends_with('/')
            && !trimmed[1..trimmed.len() - 1].contains('/')
        {
            phonetic = Some(trimmed.to_string());
            continue;
        }
        body_lines.push(line);
    }

    let body = body_lines.join("\n").trim().to_string();
    (body, phonetic, alternatives, notes)
}

/// 告诉界面现在用的是哪家大模型。翻译不接独立 API，借的是当前协议的
/// 对话模型，所以如实报出协议和模型名。
#[tauri::command]
pub fn translate_engine(app: AppHandle) -> serde_json::Value {
    // 只读翻译自己的配置，和聊天室那份分开。
    let config = translate_config::load(&app);
    let protocol = match config.effective_protocol(&app) {
        Protocol::Doubao => "doubao",
        Protocol::OpenAi => "openai",
    };
    serde_json::json!({
        "protocol": protocol,
        "label": config.display(&app),
    })
}

/// 译文 + 可选音标 + 备选译法 + 说明。整句翻译时 phonetic 是 None。
#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TranslateResult {
    pub text: String,
    pub phonetic: Option<String>,
    #[serde(default)]
    pub alternatives: Vec<String>,
    #[serde(default)]
    pub notes: Option<String>,
}

/// 把前端传来的 data URL 拆成 (mime, 字节)。
fn decode_data_url(data: &str) -> Option<(String, Vec<u8>)> {
    use base64::Engine;
    let rest = data.strip_prefix("data:")?;
    let (meta, payload) = rest.split_once(',')?;
    let mime = meta.split(';').next().unwrap_or("image/png").to_string();
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(payload.trim())
        .ok()?;
    if bytes.is_empty() {
        return None;
    }
    Some((mime, bytes))
}

/// 豆包侧：先把图片上传拿到 uri/identifier，再作为 attachment_block 发出去。
/// 暂时不用了（翻译先只走 OpenAI 协议），保留着以后接回来。
#[allow(dead_code)]
async fn ask_doubao_images(
    app: &AppHandle,
    prompt: &str,
    images: &[String],
) -> Result<String, String> {
    use crate::agent::doubao::body::Mode;
    use crate::agent::doubao::client::Chat;
    use crate::agent::doubao::upload::Attachment;

    if images.is_empty() {
        return ask_doubao(app, prompt).await;
    }

    let mut chat = Chat::open_from_app(app)?;
    let attachments: Vec<Attachment> = images
        .iter()
        .enumerate()
        .filter_map(|(index, data)| {
            let (mime, bytes) = decode_data_url(data)?;
            // mime 的 subtype 基本就是扩展名，唯独 jpeg 要写成 jpg。
            let subtype = mime.rsplit('/').next().unwrap_or("png");
            let extension = if subtype == "jpeg" { "jpg" } else { subtype };
            Some(Attachment {
                name: format!("translate-{index}.{extension}"),
                bytes,
            })
        })
        .collect();

    let batch = chat.upload(&attachments).await?;
    let outcome = chat
        .send_with_attachments(prompt, Mode::Fast, &batch)
        .await?;
    Ok(outcome.text)
}

/// OpenAI 协议侧：content 用数组，文字和 image_url 混排。
/// 模型认不认图是它自己的事——不认的话它会回一句「看不到图片」，
/// 那句话照样返回给用户，不要在这里提前拦掉。
async fn ask_openai_images(
    app: &AppHandle,
    prompt: &str,
    model: &str,
    effort: &str,
    images: &[String],
) -> Result<String, String> {
    let config = models::snapshot(app)?;
    if config.api_key.is_empty() {
        return Err("还没配置 API Key".into());
    }
    crate::agent::doubao::util::install_crypto_provider();

    let mut content = vec![serde_json::json!({ "type": "text", "text": prompt })];
    for data in images {
        content.push(serde_json::json!({
            "type": "image_url",
            "image_url": { "url": data },
        }));
    }

    let mut body = serde_json::json!({
        "model": model,
        "messages": [{ "role": "user", "content": content }],
        "stream": false,
    });
    if !effort.is_empty() && effort != "off" {
        body["reasoning_effort"] = serde_json::json!(effort);
    }

    let response = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(120))
        .build()
        .map_err(|error| error.to_string())?
        .post(format!(
            "{}/chat/completions",
            config.base_url.trim_end_matches('/')
        ))
        .bearer_auth(&config.api_key)
        .json(&body)
        .send()
        .await
        .map_err(|error| format!("请求失败：{error}"))?;

    if !response.status().is_success() {
        let status = response.status();
        let detail = response.text().await.unwrap_or_default();
        return Err(format!(
            "接口返回 {status}：{}",
            detail.chars().take(300).collect::<String>()
        ));
    }

    let value: serde_json::Value = response.json().await.map_err(|error| error.to_string())?;
    let text = value["choices"][0]["message"]["content"]
        .as_str()
        .unwrap_or("")
        .to_string();
    Ok(text)
}

/// 翻译入口。协议、模型、强度都取自翻译自己的配置。
#[tauri::command]
pub async fn translate_text(
    app: AppHandle,
    text: String,
    source: String,
    target: String,
    domain: String,
    images: Option<Vec<String>>,
) -> Result<TranslateResult, String> {
    let content = text.trim();
    let images = images.unwrap_or_default();
    if content.is_empty() && images.is_empty() {
        return Err("没有要翻译的内容".into());
    }

    let base = build_prompt(content, &source, &target, &domain);
    let prompt = if images.is_empty() {
        base
    } else if content.is_empty() {
        // 纯图片要单独写指令：只说「翻译下面的内容」，下面又是空的，
        // 模型会理解成「识别一下」，只给 OCR 结果。
        // target 为空表示方向未知（图里什么语言得看了才知道），交给模型判断。
        let target_label = if target.trim().is_empty() {
            "与原文不同的语言——原文是中文就翻成英文，原文是其他语言就翻成简体中文"
                .to_string()
        } else {
            language_name(&target).to_string()
        };
        format!(
            "把图片里的所有文字翻译成{}。{}\n\
             只输出译文，不要输出原文，不要逐字对照，不要解释。\n\
             图片里有几段就翻几段，段落之间用一个空行隔开。",
            target_label,
            domain_hint(&domain),
        )
    } else {
        // 两边都有。不写清「图片也要翻」，模型会把它当上下文忽略掉。
        format!(
            "下面有一段文字和 {} 张图片。\n\
             把**文字里的内容和图片里的文字**都翻译成{}。{}\n\
             先输出文字的译文；如果图片里也有文字，再空一行输出图片里的译文。\n\
             图片里没有文字就只输出文字的译文，不要提到「图片里没有文字」。\n\
             两边都不要输出原文，不要解释。",
            images.len(),
            language_name(&target),
            domain_hint(&domain),
        ) + "\n\n" + content
    };

    let config = translate_config::load(&app);
    let raw = match config.effective_protocol(&app) {
        // 豆包链路暂时关掉（见 translate_config::effective_protocol）。
        Protocol::Doubao => {
            return Err("翻译暂时只支持 OpenAI 协议的模型，请在模型菜单里换一个。".into())
        }
        Protocol::OpenAi => {
            let model = config.effective_model(&app);
            let effort = config.effective_reasoning(&app);
            ask_openai_images(&app, &prompt, &model, &effort, &images).await?
        }
    };

    let trimmed = raw.trim().trim_matches('"').trim();
    if trimmed.is_empty() {
        return Err("模型没有返回内容".into());
    }

    let (body, mut phonetic, mut alternatives, notes) = parse_result(trimmed);
    if body.trim().is_empty() {
        return Err("模型没有返回内容".into());
    }
    if !wants_phonetic(content, &target) {
        phonetic = None;
    }
    if !allows_alternatives(content) {
        alternatives.clear();
    }

    // 落库。失败不影响这次翻译的结果——用户要的是译文，不是历史记录。
    let entry = crate::app::storage::TranslationEntry {
        id: uuid::Uuid::new_v4().to_string(),
        source_lang: source.clone(),
        target_lang: target.clone(),
        domain: domain.clone(),
        input: content.to_string(),
        image_count: images.len() as i64,
        output: body.clone(),
        phonetic: phonetic.clone(),
        alternatives: alternatives.clone(),
        notes: notes.clone(),
        engine: config.label(&app),
        created_at: std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|elapsed| elapsed.as_millis() as i64)
            .unwrap_or_default(),
    };
    {
        use tauri::Manager;
        if let Some(storage) = app.try_state::<crate::app::storage::Storage>() {
            let _ = storage.save_translation(&entry);
        }
    }

    Ok(TranslateResult {
        text: body,
        phonetic,
        alternatives,
        notes,
    })
}

/// 翻译历史，最近的在前。
#[tauri::command]
pub fn list_translations(
    app: AppHandle,
    limit: Option<i64>,
) -> Result<Vec<crate::app::storage::TranslationEntry>, String> {
    use tauri::Manager;
    let storage = app
        .try_state::<crate::app::storage::Storage>()
        .ok_or("存储还没初始化")?;
    storage.translations(limit.unwrap_or(100).clamp(1, 500))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn phonetic_on_its_own_line_is_split_out() {
        let (body, phonetic, alternatives, notes) = parse_result("机缘巧合\n/ˌserənˈdɪpəti/");
        assert_eq!(body, "机缘巧合");
        assert_eq!(phonetic.as_deref(), Some("/ˌserənˈdɪpəti/"));
        assert!(alternatives.is_empty());
        assert!(notes.is_none());
    }

    #[test]
    fn sentence_without_phonetic_keeps_everything() {
        let (body, phonetic, _, _) = parse_result("这是一整句译文。");
        assert_eq!(body, "这是一整句译文。");
        assert!(phonetic.is_none());
    }

    #[test]
    fn slash_inside_a_line_is_not_a_phonetic() {
        let (body, phonetic, _, _) = parse_result("路径是 /usr/local/bin");
        assert_eq!(body, "路径是 /usr/local/bin");
        assert!(phonetic.is_none());
    }

    #[test]
    fn empty_input_yields_empty_body() {
        let (body, phonetic, _, _) = parse_result("");
        assert!(body.is_empty());
        assert!(phonetic.is_none());
    }

    #[test]
    fn too_short_slash_line_is_not_a_phonetic() {
        assert!(parse_result("译文\n//").1.is_none());
    }

    #[test]
    fn absolute_path_on_its_own_line_is_not_a_phonetic() {
        let (body, phonetic, _, _) = parse_result("译文\n/usr/local/bin");
        assert!(phonetic.is_none(), "路径不该被当成音标");
        assert!(body.contains("译文"));
    }

    #[test]
    fn alternatives_and_notes_are_split_out() {
        let raw = "机器学习是人工智能的一个分支。\n备选：Machine learning is a subfield of AI.\n备选：ML is a branch of AI.\n说明：branch 在技术语境下可译作“分支”。";
        let (body, phonetic, alternatives, notes) = parse_result(raw);
        assert_eq!(body, "机器学习是人工智能的一个分支。");
        assert!(phonetic.is_none());
        assert_eq!(alternatives.len(), 2);
        assert_eq!(alternatives[0], "Machine learning is a subfield of AI.");
        assert_eq!(notes.as_deref(), Some("branch 在技术语境下可译作“分支”。"));
    }

    #[test]
    fn alternatives_are_capped_at_three() {
        let raw = "译。\n备选：a\n备选：b\n备选：c\n备选：d";
        let (_, _, alternatives, _) = parse_result(raw);
        assert_eq!(alternatives.len(), 3);
    }

    #[test]
    fn auto_source_says_auto_and_carries_the_text() {
        let prompt = build_prompt("hello", "auto", "zh-CN", "general");
        assert!(prompt.contains("自动判断源语言"), "auto 时说明交给模型判断");
        assert!(prompt.contains("简体中文"), "要出现目标语言名");
        assert!(prompt.contains("hello"), "原文必须拼进去");
    }

    #[test]
    fn explicit_source_names_the_language() {
        let prompt = build_prompt("hello", "en", "zh-CN", "general");
        assert!(prompt.contains("英语"), "明确指定源语言时要写出语言名");
        assert!(!prompt.contains("自动判断源语言"));
    }

    #[test]
    fn domain_hint_is_injected() {
        let tech = build_prompt("x", "auto", "en", "tech");
        assert!(tech.contains("技术文档"), "技术领域提示要带上");
        let legal = build_prompt("x", "auto", "en", "legal");
        assert!(legal.contains("法律文本"));
    }

    #[test]
    fn phonetic_only_when_target_is_english_word() {
        assert!(wants_phonetic("serendipity", "zh-CN") == false);
        assert!(wants_phonetic("运气好", "en"));
        assert!(wants_phonetic("serendipity", "en"));
        assert!(!wants_phonetic("这是一整句话，不是词", "en"));
        assert!(!wants_phonetic("a long english sentence here", "en"));
        assert!(!wants_phonetic("hello", "ja"));
    }

    #[test]
    fn alternatives_only_for_short_input() {
        assert!(allows_alternatives("幸运"));
        assert!(allows_alternatives("serendipity"));
        assert!(allows_alternatives("good luck"));
        assert!(!allows_alternatives("这是一整句话，不是词"));
        assert!(!allows_alternatives("The quick brown fox jumps over the lazy dog."));
        assert!(!allows_alternatives("第一行\n第二行"));
    }

    #[test]
    fn long_input_prompt_does_not_ask_for_alternatives_or_phonetic() {
        let prompt = build_prompt("这是一段比较长的中文句子，用来测试备选。", "auto", "en", "general");
        assert!(!prompt.contains("备选："), "长句不该要求备选");
        assert!(!prompt.contains("IPA 音标"), "长句不该要求音标");
    }
}
