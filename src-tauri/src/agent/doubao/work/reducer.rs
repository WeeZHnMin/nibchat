use serde::Serialize;
use serde_json::Value;
use std::collections::{BTreeMap, HashMap};

use super::super::{risk, sse};

const MAX_RESULT_CHARS: usize = 64_000;

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkBlock {
    pub id: String,
    pub kind: String,
    pub title: String,
    pub status: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parent_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub result: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub exit_code: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub duration_seconds: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub link_name: Option<String>,
}

impl WorkBlock {
    fn new(id: String, kind: &str, title: &str, status: &str) -> Self {
        Self {
            id,
            kind: kind.to_string(),
            title: title.to_string(),
            status: status.to_string(),
            parent_id: None,
            text: None,
            command: None,
            result: None,
            exit_code: None,
            duration_seconds: None,
            url: None,
            link_name: None,
        }
    }
}

pub struct WorkOutcome {
    pub answer: String,
    pub events: BTreeMap<String, usize>,
    pub answer_finished: bool,
}

pub struct WorkReducer {
    blocks: HashMap<String, WorkBlock>,
    events: BTreeMap<String, usize>,
    answer: String,
    last_written_file: Option<String>,
    answer_finished: bool,
    error: Option<String>,
}

impl Default for WorkReducer {
    fn default() -> Self {
        Self::new()
    }
}

impl WorkReducer {
    pub fn new() -> Self {
        Self {
            blocks: HashMap::new(),
            events: BTreeMap::new(),
            answer: String::new(),
            last_written_file: None,
            answer_finished: false,
            error: None,
        }
    }

    pub fn take_error(&mut self) -> Option<String> {
        self.error.take()
    }

    pub fn apply(&mut self, event: &sse::Event) -> Vec<WorkBlock> {
        *self.events.entry(event.name.clone()).or_insert(0) += 1;
        let Some(value) = serde_json::from_str::<Value>(&event.data).ok() else {
            return Vec::new();
        };
        match event.name.as_str() {
            "STREAM_ERROR" => {
                self.error = Some(risk::from_stream_error(&event.data).detail());
                Vec::new()
            }
            "SSE_REPLY_END" => {
                let end_type = value.get("end_type").and_then(Value::as_i64);
                if end_type == Some(1) {
                    self.answer_finished = true;
                    if let Some(brief) = value
                        .pointer("/msg_finish_attr/brief")
                        .and_then(Value::as_str)
                        .filter(|text| !text.trim().is_empty())
                    {
                        let current = self.answer.trim();
                        let current_plain = plain_text(current);
                        let brief_plain = plain_text(brief);
                        let recovered = current.is_empty()
                            || (brief_plain.chars().count() > current_plain.chars().count()
                                && brief_plain.starts_with(&current_plain));
                        if recovered {
                            self.answer = brief.to_string();
                            let mut block = self
                                .blocks
                                .values()
                                .find(|block| block.kind == "text")
                                .cloned()
                                .unwrap_or_else(|| WorkBlock::new("text-brief".into(), "text", "", "done"));
                            block.text = Some(self.answer.clone());
                            block.status = "done".into();
                            return vec![block];
                        }
                    }
                    if let Some(mut block) = self
                        .blocks
                        .values()
                        .find(|block| block.kind == "text")
                        .cloned()
                    {
                        if block.text.as_deref() == Some(self.answer.as_str())
                            && block.status == "running"
                        {
                            block.status = "done".into();
                            return self.emit(block).into_iter().collect();
                        }
                    }
                }
                Vec::new()
            }
            "CHUNK_DELTA" => {
                let Some(delta) = value
                    .get("text")
                    .and_then(Value::as_str)
                    .filter(|text| !text.is_empty())
                else {
                    return Vec::new();
                };
                let id = self
                    .blocks
                    .values()
                    .find(|block| block.kind == "text")
                    .map(|block| block.id.clone())
                    .unwrap_or_else(|| "text-stream".to_string());
                self.append_text(&id, delta, false).into_iter().collect()
            }
            "STREAM_MSG_NOTIFY" => value
                .pointer("/content/content_block")
                .and_then(Value::as_array)
                .map(|blocks| {
                    blocks
                        .iter()
                        .filter_map(|block| self.apply_block(block))
                        .collect()
                })
                .unwrap_or_default(),
            "STREAM_CHUNK" => {
                let mut out = Vec::new();
                if let Some(ops) = value.get("patch_op").and_then(Value::as_array) {
                    for op in ops {
                        if op.get("patch_object").and_then(Value::as_i64) != Some(1) {
                            continue;
                        }
                        if let Some(blocks) = op
                            .pointer("/patch_value/content_block")
                            .and_then(Value::as_array)
                        {
                            for block in blocks {
                                if let Some(update) = self.apply_block(block) {
                                    out.push(update);
                                }
                            }
                        }
                    }
                }
                out
            }
            _ => Vec::new(),
        }
    }

    fn emit(&mut self, next: WorkBlock) -> Option<WorkBlock> {
        if self.blocks.get(&next.id) == Some(&next) {
            return None;
        }
        self.blocks.insert(next.id.clone(), next.clone());
        Some(next)
    }

    fn apply_block(&mut self, block: &Value) -> Option<WorkBlock> {
        let block_type = block.get("block_type").and_then(Value::as_i64).unwrap_or(0);
        let id = block
            .get("block_id")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .to_string();
        if id.is_empty() {
            return None;
        }
        let finish = block
            .get("is_finish")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        match block_type {
            10000 => self.apply_text(block, &id, finish),
            10091 => self.apply_elapsed(block, &id, finish),
            10040 => None,
            10019 => self.apply_operation(block, &id, finish),
            10051 => self.apply_link(block, &id),
            _ => None,
        }
    }

    fn apply_text(&mut self, block: &Value, id: &str, finish: bool) -> Option<WorkBlock> {
        let delta = block
            .pointer("/content/text_block/text")
            .and_then(Value::as_str)
            .unwrap_or("");
        if delta.is_empty() {
            return None;
        }
        self.append_text(id, delta, finish)
    }

    fn append_text(&mut self, id: &str, delta: &str, finish: bool) -> Option<WorkBlock> {
        let mut next = self
            .blocks
            .get(id)
            .cloned()
            .unwrap_or_else(|| WorkBlock::new(id.to_string(), "text", "", "running"));
        if !delta.is_empty() {
            self.answer.push_str(delta);
            next.text = Some(self.answer.clone());
        }
        if finish {
            next.status = "done".into();
        }
        self.emit(next)
    }

    fn apply_elapsed(&mut self, block: &Value, id: &str, finish: bool) -> Option<WorkBlock> {
        let Some(elapsed) = block.pointer("/content/elapsed_block") else {
            return None;
        };
        let visible = elapsed
            .get("visible")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        if !visible && !finish {
            return None;
        }
        let start = elapsed.get("start_time_s").and_then(Value::as_i64);
        let end = elapsed.get("end_time_s").and_then(Value::as_i64);
        let mut next = self
            .blocks
            .get(id)
            .cloned()
            .unwrap_or_else(|| WorkBlock::new(id.to_string(), "elapsed", "云电脑", "running"));
        next.status = if finish { "done" } else { "running" }.into();
        next.duration_seconds = match (start, end) {
            (Some(start), Some(end)) if end >= start => Some(end - start),
            _ => None,
        };
        self.emit(next)
    }

    fn apply_operation(&mut self, block: &Value, id: &str, finish: bool) -> Option<WorkBlock> {
        let Some(op) = block.pointer("/content/file_operation_block") else {
            return None;
        };
        let mut next = self
            .blocks
            .get(id)
            .cloned()
            .unwrap_or_else(|| WorkBlock::new(id.to_string(), "operation", "", "running"));
        if let Some(parent) = block
            .get("parent_id")
            .and_then(Value::as_str)
            .filter(|value| !value.is_empty())
        {
            next.parent_id = Some(parent.to_string());
        }
        if op.get("operation_type").and_then(Value::as_i64) == Some(2) {
            if let Some(file_name) = op
                .get("file_name")
                .and_then(Value::as_str)
                .filter(|value| !value.is_empty())
            {
                self.last_written_file = Some(file_name.to_string());
            }
        }
        if let Some(title) = op
            .pointer("/header/summary")
            .and_then(Value::as_str)
            .filter(|value| !value.trim().is_empty())
        {
            next.title = title.trim().to_string();
        }
        if op.get("operation_type").and_then(Value::as_i64) == Some(2)
            && self.last_written_file.is_none()
        {
            self.last_written_file = next
                .title
                .split_whitespace()
                .find(|word| word.contains('.') && !word.ends_with('。'))
                .map(str::to_string);
        }
        if let Some(display) = op.get("display_content") {
            if let Some(command) = display
                .get("operation")
                .and_then(Value::as_str)
                .filter(|value| !value.is_empty())
            {
                next.command = Some(command.to_string());
            }
            if let Some(result) = display.get("result").and_then(Value::as_str) {
                next.result = Some(truncate_result(result));
            }
            if let Some(code) = display.get("exit_code").and_then(Value::as_i64) {
                next.exit_code = Some(code);
            }
        }
        if finish {
            let failed = next.exit_code.unwrap_or(0) != 0;
            next.status = if failed { "failed" } else { "done" }.into();
        } else {
            next.status = "running".into();
        }
        if next.title.is_empty() {
            next.title = if finish {
                "云电脑操作"
            } else {
                "正在云电脑执行…"
            }
            .into();
        }
        self.emit(next)
    }

    fn apply_link(&mut self, block: &Value, id: &str) -> Option<WorkBlock> {
        let link = block.pointer("/content/link_block")?;
        let url = link
            .get("url")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| value.starts_with("https://") || value.starts_with("http://"))?
            .to_string();
        let link_name = link
            .get("name")
            .and_then(Value::as_str)
            .filter(|value| !value.trim().is_empty())
            .map(str::trim)
            .map(str::to_string);
        let title = self
            .last_written_file
            .as_deref()
            .and_then(file_stem)
            .or_else(|| link_name.clone())
            .unwrap_or_else(|| "云端产物".into());
        let mut next = self
            .blocks
            .get(id)
            .cloned()
            .unwrap_or_else(|| WorkBlock::new(id.to_string(), "artifact", &title, "done"));
        next.kind = "artifact".into();
        next.status = "done".into();
        next.title = title;
        next.url = Some(url);
        next.link_name = link_name;
        self.emit(next)
    }

    pub fn outcome(mut self) -> WorkOutcome {
        WorkOutcome {
            answer: std::mem::take(&mut self.answer),
            events: std::mem::take(&mut self.events),
            answer_finished: self.answer_finished,
        }
    }
}

fn truncate_result(text: &str) -> String {
    if text.chars().count() <= MAX_RESULT_CHARS {
        return text.to_string();
    }
    let mut out: String = text.chars().take(MAX_RESULT_CHARS).collect();
    out.push_str("\n…（云电脑输出过长，已截断）");
    out
}

fn file_stem(name: &str) -> Option<String> {
    let base = name.rsplit(['/', '\\']).next()?.trim();
    let stem = match base.rfind('.') {
        Some(index) if index > 0 => &base[..index],
        _ => base,
    };
    (!stem.is_empty()).then(|| stem.to_string())
}

fn plain_text(text: &str) -> String {
    text.chars().filter(|ch| ch.is_alphanumeric()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn event(name: &str, data: Value) -> sse::Event {
        sse::Event {
            name: name.into(),
            data: data.to_string(),
        }
    }

    fn chunk(blocks: Vec<Value>) -> sse::Event {
        event(
            "STREAM_CHUNK",
            json!({
                "message_id": "assistant-1",
                "patch_op": [{
                    "patch_object": 1,
                    "patch_type": 1,
                    "patch_value": {"content_block": blocks}
                }]
            }),
        )
    }

    #[test]
    fn elapsed_updates_in_place_and_reports_duration() {
        let mut reducer = WorkReducer::new();
        let notify = event(
            "STREAM_MSG_NOTIFY",
            json!({"content": {"content_block": [{
                "block_type": 10091,
                "block_id": "timer",
                "content": {"elapsed_block": {"visible": false, "start_time_s": 100}},
                "is_finish": false
            }]}}),
        );
        assert!(reducer.apply(&notify).is_empty(), "隐藏计时不应显示");
        let running = chunk(vec![json!({
            "block_type": 10091,
            "block_id": "timer",
            "content": {"elapsed_block": {"visible": true, "start_time_s": 100}},
            "is_finish": false
        })]);
        let updates = reducer.apply(&running);
        assert_eq!(updates.len(), 1);
        assert_eq!(updates[0].kind, "elapsed");
        assert_eq!(updates[0].status, "running");
        assert_eq!(updates[0].duration_seconds, None);
        let done = chunk(vec![json!({
            "block_type": 10091,
            "block_id": "timer",
            "content": {"elapsed_block": {"visible": true, "start_time_s": 100, "end_time_s": 103}},
            "is_finish": true,
            "control_info": {"is_collapsed": true}
        })]);
        let updates = reducer.apply(&done);
        assert_eq!(updates.len(), 1);
        assert_eq!(updates[0].status, "done");
        assert_eq!(updates[0].duration_seconds, Some(3));
    }

    #[test]
    fn operation_merges_progress_and_final_display() {
        let mut reducer = WorkReducer::new();
        let first = chunk(vec![json!({
            "block_type": 10019,
            "block_id": "op-1",
            "parent_id": "think-1",
            "content": {"file_operation_block": {
                "operation_type": 1,
                "header": {"summary": "继续处理任务中"},
                "scene": 1
            }},
            "is_finish": false,
            "patch_type": 2
        })]);
        let running = reducer.apply(&first);
        assert_eq!(running[0].status, "running");
        assert_eq!(running[0].title, "继续处理任务中");
        assert_eq!(running[0].parent_id.as_deref(), Some("think-1"));
        let progress = chunk(vec![json!({
            "block_type": 10019,
            "block_id": "op-1",
            "content": {"file_operation_block": {
                "operation_type": 1,
                "header": {"summary": "获取当前工作目录"},
                "scene": 1
            }},
            "is_finish": false,
            "patch_type": 2
        })]);
        assert_eq!(reducer.apply(&progress)[0].title, "获取当前工作目录");
        let done = chunk(vec![json!({
            "block_type": 10019,
            "block_id": "op-1",
            "content": {"file_operation_block": {
                "operation_type": 1,
                "file_type": "shell",
                "file_content_type": "shell",
                "header": {"summary": "获取当前工作目录"},
                "scene": 1,
                "display_content": {
                    "operation": "pwd",
                    "result": "/home/user/Doubao/chats/c1",
                    "exit_code": 0
                }
            }},
            "is_finish": true,
            "patch_type": 1
        })]);
        let final_update = reducer.apply(&done);
        assert_eq!(final_update.len(), 1);
        let op = &final_update[0];
        assert_eq!(op.status, "done");
        assert_eq!(op.command.as_deref(), Some("pwd"));
        assert_eq!(op.result.as_deref(), Some("/home/user/Doubao/chats/c1"));
        assert_eq!(op.exit_code, Some(0));
        assert_eq!(op.parent_id.as_deref(), Some("think-1"));
        assert!(reducer.apply(&done).is_empty(), "相同快照不重复发");
    }

    #[test]
    fn nonzero_exit_is_failed_and_result_is_bounded() {
        let mut reducer = WorkReducer::new();
        let huge = "x".repeat(MAX_RESULT_CHARS + 50);
        let ev = chunk(vec![json!({
            "block_type": 10019,
            "block_id": "op-2",
            "content": {"file_operation_block": {
                "operation_type": 1,
                "header": {"summary": "运行失败"},
                "display_content": {"operation": "false", "result": huge, "exit_code": 127}
            }},
            "is_finish": true
        })]);
        let out = reducer.apply(&ev);
        assert_eq!(out[0].status, "failed");
        assert_eq!(out[0].exit_code, Some(127));
        let result = out[0].result.as_ref().unwrap();
        assert!(result.ends_with("已截断）"));
        assert!(result.chars().count() < MAX_RESULT_CHARS + 40);
    }

    #[test]
    fn text_chunks_accumulate_and_reply_end_supplies_fallback() {
        let mut reducer = WorkReducer::new();
        let a = reducer.apply(&chunk(vec![json!({
            "block_type": 10000,
            "block_id": "answer",
            "content": {"text_block": {"text": "收到"}},
            "is_finish": false
        })]));
        let b = reducer.apply(&chunk(vec![json!({
            "block_type": 10000,
            "block_id": "answer",
            "content": {"text_block": {"text": "。"}},
            "is_finish": true
        })]));
        assert_eq!(a[0].text.as_deref(), Some("收到"));
        assert_eq!(b[0].text.as_deref(), Some("收到。"));
        assert_eq!(b[0].status, "done");
        assert!(reducer.take_error().is_none());
        let end = reducer.apply(&event(
            "SSE_REPLY_END",
            json!({"end_type": 1, "msg_finish_attr": {"brief": "不应覆盖已有正文"}}),
        ));
        assert!(end.is_empty());
        assert!(reducer.answer_finished);
        reducer.apply(&event("SSE_REPLY_END", json!({"end_type": 3})));
        let out = reducer.outcome();
        assert_eq!(out.answer, "收到。");
        assert!(out.events["SSE_REPLY_END"] == 2);
    }

    #[test]
    fn empty_stream_uses_brief_fallback_and_unknown_blocks_are_counted() {
        let mut reducer = WorkReducer::new();
        let updates = reducer.apply(&chunk(vec![json!({
            "block_type": 99999,
            "block_id": "future",
            "content": {}
        })]));
        assert!(updates.is_empty());
        let fallback = reducer.apply(&event(
            "SSE_REPLY_END",
            json!({"end_type": 1, "msg_finish_attr": {"brief": "最终摘要"}}),
        ));
        assert_eq!(fallback[0].text.as_deref(), Some("最终摘要"));
        assert_eq!(reducer.outcome().answer, "最终摘要");
    }

    #[test]
    fn stream_error_becomes_reader_error() {
        let mut reducer = WorkReducer::new();
        let ev = event(
            "STREAM_ERROR",
            json!({"error_code": 710022004, "error_msg": "rate limited", "extra": {"decision": "{\"type\":\"verify\",\"log_id\":\"L1\"}"}}),
        );
        assert!(reducer.apply(&ev).is_empty());
        let error = reducer.take_error().unwrap();
        assert!(error.contains("身份验证"));
        assert!(error.contains("L1"));
    }

    #[test]
    fn final_brief_recovers_answer_when_markdown_chunks_stopped_early() {
        let mut reducer = WorkReducer::new();
        let partial = reducer.apply(&chunk(vec![json!({
            "block_type": 10000,
            "block_id": "answer",
            "content": {"text_block": {"text": "页面做好了，\n\n**页"}},
            "is_finish": false
        })]));
        assert_eq!(partial[0].text.as_deref(), Some("页面做好了，\n\n**页"));
        let recovered = reducer.apply(&event(
            "SSE_REPLY_END",
            json!({"end_type": 1, "msg_finish_attr": {"brief": "页面做好了，页面包含时钟和计数器。"}}),
        ));
        assert_eq!(recovered.len(), 1);
        assert_eq!(
            recovered[0].text.as_deref(),
            Some("页面做好了，页面包含时钟和计数器。")
        );
        assert_eq!(recovered[0].status, "done");
        assert_eq!(reducer.outcome().answer, "页面做好了，页面包含时钟和计数器。");
    }

    #[test]
    fn continuation_chunk_delta_appends_and_keeps_accumulated_answer() {
        let mut reducer = WorkReducer::new();
        reducer.apply(&chunk(vec![json!({
            "block_type": 10000,
            "block_id": "answer",
            "content": {"text_block": {"text": "第一段，"}},
            "is_finish": false
        })]));
        let update = reducer.apply(&event("CHUNK_DELTA", json!({"text": "第二段。"})));
        assert_eq!(update.len(), 1);
        assert_eq!(update[0].text.as_deref(), Some("第一段，第二段。"));
        let done = reducer.apply(&event(
            "SSE_REPLY_END",
            json!({"end_type": 1, "msg_finish_attr": {"brief": "第一段，第二段。"}}),
        ));
        assert_eq!(done.len(), 1);
        assert_eq!(done[0].status, "done");
        assert_eq!(done[0].text.as_deref(), Some("第一段，第二段。"));
        assert_eq!(reducer.outcome().answer, "第一段，第二段。");
    }

    #[test]
    fn published_link_becomes_artifact_named_after_written_file() {
        let mut reducer = WorkReducer::new();
        let write = chunk(vec![json!({
            "block_type": 10019,
            "block_id": "write",
            "content": {"file_operation_block": {
                "operation_type": 2,
                "file_type": "diff",
                "file_name": "simple-page.html",
                "header": {"summary": "生成网页代码 simple-page.html"},
                "display_content": {"operation": "Write ..."}
            }},
            "is_finish": true
        })]);
        reducer.apply(&write);
        let link = chunk(vec![json!({
            "block_type": 10051,
            "block_id": "published",
            "content": {"link_block": {
                "url": "https://example.doubao.link/app/demo",
                "name": "简单网页",
                "content_type": ""
            }},
            "is_finish": true
        })]);
        let cards = reducer.apply(&link);
        assert_eq!(cards.len(), 1);
        assert_eq!(cards[0].kind, "artifact");
        assert_eq!(cards[0].title, "simple-page");
        assert_eq!(
            cards[0].url.as_deref(),
            Some("https://example.doubao.link/app/demo")
        );
        assert!(reducer.apply(&link).is_empty());
    }
}
