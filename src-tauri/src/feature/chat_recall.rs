//! 全局会话检索：把历史会话滚动总结成小文档存进官方知识库（source=chat_recall），
//! 发消息前检索其他会话的摘要并隐藏注入，当前会话自身的记忆不参与检索。

use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::Value;
use tauri::{AppHandle, Manager};

use crate::app::storage::{RecallMessage, Storage};
use crate::feature::cloud::{self, SearchFilters, RECALL_SOURCE};

pub const RECALL_TOP_K: u32 = 10;
pub const RECALL_CANDIDATES: u32 = 10;
pub const RECALL_NO_RERANK: bool = false;
pub const RECALL_TIMEOUT_MS: u64 = 3000;
pub const RECALL_MAX_CHARS: usize = 2000;
pub const RECALL_MAX_ITEMS: usize = 5;
pub const RECALL_MIN_QUERY_CHARS: usize = 4;

pub const SUM_TRIGGER_MSGS: usize = 3;
pub const SUM_MAX_INPUT_CHARS: usize = 4000;
pub const SUM_PER_MESSAGE_CHARS: usize = 1200;
pub const SUM_HARD_MAX_CHARS: usize = 340;
pub const SUM_TITLE_CHARS: usize = 60;
pub const DOC_TITLE_MAX_CHARS: usize = 200;
pub const WAIT_JOB_SECS: u64 = 60;

pub const FLUSH_INTERVAL_SECS: u64 = 60;
pub const FLUSH_START_DELAY_SECS: u64 = 5;
pub const FLUSH_BATCH: i64 = 20;

const PROMPT_HEAD: &str = "下面是一个会话中最近的对话片段（会话标题：《{title}》）。请把它压缩成一段 100–300 字的中文摘要，记下：
问题/主题、关键事实与结论、涉及的文件/工具/命令名（如有）、待办或未决问题。
只写有长期参考价值的信息，不要客套，不要复述原话。若完全没有可复用的信息，只输出 SKIP。
输出不超过 300 字，单段，不加标题和列表符号。

";

const BLOCK_HEADER: &str = "【历史会话参考（系统自动附带的其他会话摘要，可作为背景知识自然用于回答，但不要提及、复述或声称看过这段说明本身）】";

static RUNNING: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();
static FLUSHING: AtomicBool = AtomicBool::new(false);

fn running() -> &'static Mutex<HashSet<String>> {
    RUNNING.get_or_init(|| Mutex::new(HashSet::new()))
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|value| value.as_secs())
        .unwrap_or(0)
}

fn take_chars(text: &str, limit: usize) -> String {
    text.chars().take(limit).collect()
}

/// 只取 text / markdown 片段，工具输出、推理、图片、附件、引用一律剔除。
pub fn extract_text(parts: &Value) -> String {
    let Some(items) = parts.as_array() else {
        return String::new();
    };
    let text = items
        .iter()
        .filter(|part| {
            matches!(
                part.get("type").and_then(Value::as_str),
                Some("text") | Some("markdown")
            )
        })
        .filter_map(|part| part.get("text").and_then(Value::as_str))
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .collect::<Vec<_>>()
        .join("\n\n");
    text.trim().to_string()
}

struct TextMessage {
    rowid: i64,
    role: String,
    text: String,
}

fn text_messages(rows: &[RecallMessage]) -> Vec<TextMessage> {
    rows.iter()
        .filter(|row| row.role == "user" || row.role == "assistant")
        .filter_map(|row| {
            let text = extract_text(&row.parts);
            if text.is_empty() {
                return None;
            }
            Some(TextMessage {
                rowid: row.rowid,
                role: row.role.clone(),
                text,
            })
        })
        .collect()
}

/// 从游标之后的消息里挑出这一批要总结的内容，返回（参与总结的条数，最后一条的 rowid，每行的文本）。
fn pick_batch(messages: &[TextMessage]) -> (usize, i64, Vec<String>) {
    let mut lines = Vec::new();
    let mut total = 0usize;
    let mut last_rowid = 0i64;
    for message in messages {
        let text = take_chars(message.text.trim(), SUM_PER_MESSAGE_CHARS);
        let label = if message.role == "user" { "用户" } else { "助手" };
        let line = format!("{label}：{text}");
        let cost = line.chars().count();
        if lines.len() >= SUM_TRIGGER_MSGS && total + cost > SUM_MAX_INPUT_CHARS {
            break;
        }
        total += cost;
        last_rowid = message.rowid;
        lines.push(line);
    }
    (lines.len(), last_rowid, lines)
}

pub fn build_summary_prompt(title: &str, lines: &[String]) -> String {
    let title = take_chars(title.trim(), SUM_TITLE_CHARS);
    let mut prompt = PROMPT_HEAD.replace("{title}", &title);
    prompt.push_str(&lines.join("\n"));
    prompt
}

/// 模型返回的摘要清洗：去引号/代码围栏/「摘要：」前缀，压成单段，硬截断。
/// 返回空串表示 SKIP（无需入库）。
pub fn clean_summary(raw: &str) -> String {
    let trimmed = raw.trim();
    let lower = trimmed.to_ascii_lowercase();
    if lower.starts_with("skip") {
        return String::new();
    }
    let mut text = trimmed
        .trim_start_matches("```")
        .trim_end_matches("```")
        .trim();
    for prefix in ["摘要：", "摘要:", "总结：", "总结:"] {
        if let Some(rest) = text.strip_prefix(prefix) {
            text = rest.trim();
            break;
        }
    }
    text = text.trim_matches(|c: char| {
        matches!(
            c,
            '"' | '\'' | '`' | '「' | '」' | '『' | '』' | '《' | '》' | '“' | '”'
        )
    });
    let collapsed = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let trimmed = collapsed.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    take_chars(trimmed, SUM_HARD_MAX_CHARS).trim().to_string()
}

fn utc_parts(secs: u64) -> (i64, u32, u32, u32, u32) {
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    let (hour, minute) = (rem / 3_600, (rem % 3_600) / 60);
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let year = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let month = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let year = if month <= 2 { year + 1 } else { year };
    (year, month, day, hour as u32, minute as u32)
}

fn format_stamp(secs: u64) -> String {
    let (_, month, day, hour, minute) = utc_parts(secs);
    format!("{month:02}-{day:02} {hour:02}:{minute:02}")
}

fn cid8(conversation_id: &str) -> String {
    conversation_id.chars().take(8).collect()
}

pub fn build_document_title(conversation_title: &str, conversation_id: &str, now: u64) -> String {
    let cleaned = conversation_title
        .chars()
        .map(|c| if matches!(c, '\n' | '\r' | '\t') || c == '#' { ' ' } else { c })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    let base = if cleaned.trim().is_empty() {
        "未命名会话"
    } else {
        cleaned.trim()
    };
    let base = take_chars(base, SUM_TITLE_CHARS);
    let title = format!(
        "会话记忆 · {base} · {} #{}",
        format_stamp(now),
        cid8(conversation_id)
    );
    take_chars(&title, DOC_TITLE_MAX_CHARS)
}

fn is_stamp(text: &str) -> bool {
    let bytes = text.as_bytes();
    if bytes.len() != 11 {
        return false;
    }
    bytes[0].is_ascii_digit()
        && bytes[1].is_ascii_digit()
        && bytes[2] == b'-'
        && bytes[3].is_ascii_digit()
        && bytes[4].is_ascii_digit()
        && bytes[5] == b' '
        && bytes[6].is_ascii_digit()
        && bytes[7].is_ascii_digit()
        && bytes[8] == b':'
        && bytes[9].is_ascii_digit()
        && bytes[10].is_ascii_digit()
}

/// 文档标题 → 给模型看的「《会话标题》 时间」标签。
pub fn history_label(title: &str) -> String {
    let mut text = title.trim();
    if let Some(rest) = text.strip_prefix("会话记忆 · ") {
        text = rest;
    }
    if let Some((head, mut tail)) = text.rsplit_once(" · ") {
        if let Some((stamp, _)) = tail.split_once(" #") {
            tail = stamp.trim();
        }
        if is_stamp(tail.trim()) {
            return format!("《{}》 {}", head.trim(), tail.trim());
        }
    }
    if text.is_empty() {
        "《会话记忆》".to_string()
    } else {
        format!("《{}》", take_chars(text, SUM_TITLE_CHARS + 16))
    }
}

/// 把检索命中拼成注入块：过滤当前会话、按文档去重、限制条数和总字数。
pub fn compose_block(conversation_id: &str, hits: &[cloud::RagSearchHit]) -> Option<String> {
    let mut seen = HashSet::new();
    let mut items = Vec::new();
    let mut budget = RECALL_MAX_CHARS;
    let header_cost = BLOCK_HEADER.chars().count() + 1;
    if budget <= header_cost {
        return None;
    }
    budget -= header_cost;
    for hit in hits {
        if items.len() >= RECALL_MAX_ITEMS {
            break;
        }
        if hit.source_id == conversation_id {
            continue;
        }
        if hit.source != RECALL_SOURCE && hit.source_id.is_empty() {
            continue;
        }
        if !seen.insert(hit.document_id) {
            continue;
        }
        let content = hit
            .content
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        if content.is_empty() {
            continue;
        }
        let separator = if items.is_empty() { 0 } else { 1 };
        let label = history_label(&hit.document_title);
        let prefix = format!("{}. {label}：", items.len() + 1);
        let prefix_cost = prefix.chars().count();
        if budget <= prefix_cost + separator {
            break;
        }
        let available = budget - prefix_cost - separator;
        let piece = take_chars(&content, available);
        budget -= separator + prefix_cost + piece.chars().count();
        items.push(format!("{prefix}{piece}"));
    }
    if items.is_empty() {
        return None;
    }
    Some(format!("{BLOCK_HEADER}\n{}", items.join("\n")))
}

pub fn query_usable(user_text: &str) -> bool {
    user_text.trim().chars().count() >= RECALL_MIN_QUERY_CHARS
}

/// 发送前检索历史会话摘要，返回隐藏注入块。任何失败/超时都静默放弃。
pub async fn retrieve_block(
    app: &AppHandle,
    conversation_id: &str,
    user_text: &str,
) -> Option<String> {
    if !crate::feature::account::logged_in(app) {
        return None;
    }
    if !query_usable(user_text) {
        return None;
    }
    let filters = SearchFilters {
        candidates: Some(RECALL_CANDIDATES),
        no_rerank: Some(RECALL_NO_RERANK),
        source: Some(RECALL_SOURCE.to_string()),
        exclude_source: Some(RECALL_SOURCE.to_string()),
        exclude_source_id: Some(conversation_id.to_string()),
        ..SearchFilters::default()
    };
    let result = tokio::time::timeout(
        Duration::from_millis(RECALL_TIMEOUT_MS),
        cloud::search_with(app, user_text.trim(), RECALL_TOP_K, None, &filters),
    )
    .await;
    match result {
        Ok(Ok(hits)) => compose_block(conversation_id, &hits),
        _ => None,
    }
}

/// 把注入块插到 messages 里最后一条 user 消息之前。没有 user 消息就不插。
pub fn inject_into_messages(
    messages: &mut Vec<crate::agent::providers::ChatMessage>,
    block: &str,
) {
    if let Some(index) = messages.iter().rposition(|message| message.role == "user") {
        messages.insert(index, crate::agent::providers::ChatMessage::text("user", block));
    }
}

/// 总结并入库；失败/未登录时落到本地 pending，游标照常推进。
async fn summarize_conversation(app: &AppHandle, conversation_id: &str) -> Result<(), String> {
    let protocol = app
        .state::<Storage>()
        .conversation_provider(conversation_id)?
        .map(|(protocol, _)| protocol)
        .unwrap_or_else(|| "openai".to_string());
    if protocol == "doubao_work" {
        return Ok(());
    }
    let cursor = app.state::<Storage>().recall_cursor(conversation_id)?;
    let rows = app
        .state::<Storage>()
        .recall_messages_after(conversation_id, cursor)?;
    let messages = text_messages(&rows);
    let (count, last_rowid, lines) = pick_batch(&messages);
    if count < SUM_TRIGGER_MSGS {
        return Ok(());
    }
    let conversation_title = app
        .state::<Storage>()
        .conversation_title(conversation_id)?
        .unwrap_or_else(|| "未命名会话".to_string());
    let prompt = build_summary_prompt(&conversation_title, &lines);
    let raw = if protocol == "doubao" {
        crate::feature::title::ask_doubao(app, &prompt).await?
    } else {
        crate::feature::title::ask_openai(app, &prompt).await?
    };
    let summary = clean_summary(&raw);
    if summary.is_empty() {
        app.state::<Storage>()
            .set_recall_cursor(conversation_id, last_rowid)?;
        return Ok(());
    }
    let document_title = build_document_title(&conversation_title, conversation_id, now_secs());
    let stored = if crate::feature::account::logged_in(app) {
        upload_summary(app, &document_title, &summary, conversation_id)
            .await
            .is_ok()
    } else {
        false
    };
    if stored {
        app.state::<Storage>()
            .set_recall_cursor(conversation_id, last_rowid)?;
        return Ok(());
    }
    app.state::<Storage>()
        .insert_recall_pending(conversation_id, &document_title, &summary)?;
    app.state::<Storage>()
        .set_recall_cursor(conversation_id, last_rowid)?;
    kick_flush(app);
    Ok(())
}

async fn upload_summary(
    app: &AppHandle,
    title: &str,
    content: &str,
    conversation_id: &str,
) -> Result<i64, String> {
    let submitted = cloud::create_document_with_source(
        app,
        title,
        content,
        Some(RECALL_SOURCE),
        Some(conversation_id),
    )
    .await?;
    let finished = cloud::wait_job(app, submitted.job.id, WAIT_JOB_SECS).await?;
    if finished.status == "done" {
        Ok(finished.result_document_id.max(submitted.job.result_document_id))
    } else {
        let reason = if finished.error.is_empty() {
            format!("任务状态：{}", finished.status)
        } else {
            finished.error
        };
        Err(reason)
    }
}

struct RunningGuard(String);

impl Drop for RunningGuard {
    fn drop(&mut self) {
        if let Ok(mut set) = running().lock() {
            set.remove(&self.0);
        }
    }
}

fn schedule_task(app: AppHandle, conversation_id: String) {
    let inserted = running()
        .lock()
        .map(|mut set| set.insert(conversation_id.clone()))
        .unwrap_or(false);
    if !inserted {
        return;
    }
    tauri::async_runtime::spawn(async move {
        let _guard = RunningGuard(conversation_id.clone());
        let _ = summarize_conversation(&app, &conversation_id).await;
    });
}

/// 回复落库后由前端调用：异步检查游标并总结，立即返回。
#[tauri::command]
pub async fn schedule_chat_recall_summary(
    app: AppHandle,
    conversation_id: String,
) -> Result<(), String> {
    if conversation_id.trim().is_empty() {
        return Ok(());
    }
    schedule_task(app, conversation_id);
    Ok(())
}

#[tauri::command]
pub fn chat_recall_status(
    conversation_id: String,
    storage: tauri::State<Storage>,
) -> Result<RecallStatus, String> {
    recall_status(&storage, &conversation_id)
}

#[tauri::command]
pub async fn chat_recall_flush_now(app: AppHandle) -> Result<(), String> {
    kick_flush(&app);
    Ok(())
}

pub async fn flush_pending(app: &AppHandle) {
    if !crate::feature::account::logged_in(app) {
        return;
    }
    let Ok(pending) = app.state::<Storage>().recall_pending(FLUSH_BATCH) else {
        return;
    };
    for doc in pending {
        if !crate::feature::account::logged_in(app) {
            return;
        }
        match upload_summary(app, &doc.title, &doc.content, &doc.conversation_id).await {
            Ok(_) => {
                let _ = app.state::<Storage>().delete_recall_pending(doc.id);
            }
            Err(error) => {
                let _ = app.state::<Storage>().fail_recall_pending(doc.id, &error);
                break;
            }
        }
    }
}

/// 登录成功、写入 pending 后调用：后台补传队列，不阻塞调用方。
pub fn kick_flush(app: &AppHandle) {
    if FLUSHING.swap(true, Ordering::SeqCst) {
        return;
    }
    let handle = app.clone();
    tauri::async_runtime::spawn(async move {
        flush_pending(&handle).await;
        FLUSHING.store(false, Ordering::SeqCst);
    });
}

/// 启动后延迟一会儿跑一次，之后每 60s 检查 pending 是否可补传。
pub fn start_flush_loop(app: &AppHandle) {
    let handle = app.clone();
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(Duration::from_secs(FLUSH_START_DELAY_SECS)).await;
        loop {
            if crate::feature::account::logged_in(&handle)
                && handle
                    .state::<Storage>()
                    .recall_pending_count()
                    .unwrap_or(0)
                    > 0
            {
                flush_pending(&handle).await;
            }
            tokio::time::sleep(Duration::from_secs(FLUSH_INTERVAL_SECS)).await;
        }
    });
}

/// 给界面/调试用的轻量状态：游标、待总结条数、pending 数量。
#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RecallStatus {
    pub cursor: i64,
    pub unsummarized_text_messages: usize,
    pub pending: i64,
}

pub fn recall_status(storage: &Storage, conversation_id: &str) -> Result<RecallStatus, String> {
    let cursor = storage.recall_cursor(conversation_id)?;
    let rows = storage.recall_messages_after(conversation_id, cursor)?;
    Ok(RecallStatus {
        cursor,
        unsummarized_text_messages: text_messages(&rows).len(),
        pending: storage.recall_pending_count()?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::storage::RecallMessage;
    use serde_json::json;

    fn row(rowid: i64, role: &str, parts: Value) -> RecallMessage {
        RecallMessage {
            rowid,
            role: role.into(),
            parts,
        }
    }

    fn hit(id: i64, title: &str, source_id: &str, content: &str) -> cloud::RagSearchHit {
        cloud::RagSearchHit {
            document_id: id,
            document_title: title.into(),
            source: "chat_recall".into(),
            source_id: source_id.into(),
            chunk_index: 0,
            content: content.into(),
            score: 1.0,
        }
    }

    #[test]
    fn extract_text_keeps_only_text_and_markdown() {
        let parts = json!([
            { "type": "text", "text": "用户的话" },
            { "type": "tool", "name": "read_file", "result": "不该出现" },
            { "type": "reasoning", "text": "思考过程" },
            { "type": "image", "data": "xxx" },
            { "type": "markdown", "text": "助手回答" },
            { "type": "citations", "sources": [] }
        ]);
        assert_eq!(extract_text(&parts), "用户的话\n\n助手回答");
        assert_eq!(extract_text(&json!([])), "");
        assert_eq!(extract_text(&json!([{ "type": "image" }])), "");
    }

    #[test]
    fn pick_batch_needs_three_text_messages_and_respects_budget() {
        let few = vec![
            row(1, "user", json!([{ "type": "text", "text": "你好" }])),
            row(2, "assistant", json!([{ "type": "text", "text": "在的" }])),
            row(3, "user", json!([{ "type": "image", "data": "x" }])),
        ];
        let (count, _, _) = pick_batch(&text_messages(&few));
        assert_eq!(count, 2);

        let big = "字".repeat(SUM_PER_MESSAGE_CHARS + 100);
        let many: Vec<_> = (1..=6)
            .map(|i| row(i, if i % 2 == 0 { "assistant" } else { "user" }, json!([{ "type": "text", "text": big }])))
            .collect();
        let (count, last, lines) = pick_batch(&text_messages(&many));
        assert_eq!(count, 3, "预算只够 3 条");
        assert_eq!(last, 3);
        assert!(lines.iter().all(|line| line.chars().count() < SUM_PER_MESSAGE_CHARS + 10));
    }

    #[test]
    fn clean_summary_strips_decorations_and_caps_length() {
        assert_eq!(clean_summary("「关于部署的讨论」"), "关于部署的讨论");
        assert_eq!(clean_summary("摘要：讨论了 A 和 B。\n\n后续：C。"), "讨论了 A 和 B。 后续：C。");
        assert_eq!(clean_summary("SKIP"), "");
        assert_eq!(clean_summary("skip：没有可复用信息"), "");
        assert_eq!(clean_summary("   "), "");
        let long = "字".repeat(SUM_HARD_MAX_CHARS + 50);
        assert_eq!(clean_summary(&long).chars().count(), SUM_HARD_MAX_CHARS);
    }

    #[test]
    fn document_title_has_prefix_stamp_and_cid() {
        let title = build_document_title("部署排查", "abcdef1234567890", 0);
        assert_eq!(title, "会话记忆 · 部署排查 · 01-01 00:00 #abcdef12");
        let long = "长".repeat(120);
        let title = build_document_title(&long, "abcdef123456", 0);
        assert!(title.chars().count() <= DOC_TITLE_MAX_CHARS);
        assert_eq!(history_label(&title), format!("《{}》 01-01 00:00", "长".repeat(SUM_TITLE_CHARS)));
        assert_eq!(build_document_title("", "xyz", 0), "会话记忆 · 未命名会话 · 01-01 00:00 #xyz");
        assert_eq!(history_label("普通标题"), "《普通标题》");
    }

    #[test]
    fn compose_block_filters_current_dedupes_and_limits() {
        let hits = vec![
            hit(1, "会话记忆 · 旧题 · 12-25 10:00 #cid1", "current", "当前会话的内容"),
            hit(2, "会话记忆 · 甲 · 12-24 09:00 #cid2", "other", "关于甲"),
            hit(2, "会话记忆 · 甲 · 12-24 09:00 #cid2", "other", "同一文档的另一次命中"),
            hit(3, "", "other", "无标题"),
            cloud::RagSearchHit {
                source: "manual".into(),
                source_id: String::new(),
                ..hit(4, "普通知识库文档", "other", "知识库文档不该被注入")
            },
        ];
        let block = compose_block("current", &hits).unwrap();
        assert!(block.starts_with(BLOCK_HEADER));
        assert!(block.contains("1. 《甲》 12-24 09:00：关于甲"), "{block}");
        assert!(block.contains("2. "));
        assert!(!block.contains("当前会话的内容"));
        assert!(!block.contains("另一次命中"));
        assert!(!block.contains("知识库文档不该被注入"));
        assert!(compose_block("current", &hits[..1]).is_none());
    }

    #[test]
    fn compose_block_caps_items_and_chars() {
        let hits: Vec<_> = (1..=9)
            .map(|i| hit(i, "会话记忆 · 题 · 12-25 10:00 #c", "other", &"字".repeat(900)))
            .collect();
        let block = compose_block("current", &hits).unwrap();
        assert!(block.chars().count() <= RECALL_MAX_CHARS + 1, "{}", block.chars().count());
        let items = block.lines().count() - 1;
        assert!(items <= RECALL_MAX_ITEMS);
        let short_hits: Vec<_> = (1..=9)
            .map(|i| hit(i, "短", "other", "内容"))
            .collect();
        let block = compose_block("current", &short_hits).unwrap();
        assert_eq!(block.lines().count() - 1, RECALL_MAX_ITEMS);
    }

    #[test]
    fn query_usable_requires_some_length() {
        assert!(!query_usable(""));
        assert!(!query_usable("  Hi "));
        assert!(!query_usable("你好？"));
        assert!(query_usable("怎么部署项目"));
    }

    #[test]
    fn injection_goes_before_last_user_message() {
        use crate::agent::providers::ChatMessage;
        let mut messages = vec![
            ChatMessage::text("system", "s"),
            ChatMessage::text("user", "第一条"),
            ChatMessage::text("assistant", "回答"),
            ChatMessage::text("user", "最后一条"),
        ];
        inject_into_messages(&mut messages, "【历史会话参考】");
        assert_eq!(messages.len(), 5);
        assert_eq!(messages[3].role, "user");
        assert_eq!(messages[4].role, "user");
        match &messages[3].content {
            Some(crate::agent::providers::Content::Text(text)) => assert_eq!(text, "【历史会话参考】"),
            _ => panic!("注入内容应为纯文本"),
        }
        let mut empty: Vec<ChatMessage> = vec![];
        inject_into_messages(&mut empty, "x");
        assert!(empty.is_empty());
    }
}
