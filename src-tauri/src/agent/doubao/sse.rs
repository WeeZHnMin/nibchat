//! SSE 分帧与事件提取。
//!
//! 服务端发的是标准 SSE 的简化子集：`event:` 指定事件名，`data:` 是单行 JSON，
//! 空行表示一个事件结束。没有 `[DONE]` 哨兵，也没有显式结束事件——
//! 连接关闭就是结束。
//!
//! 已知的 5 个事件：
//! - `SSE_ACK`            建会话时返回 `conversation_id` / `section_id`
//! - `STREAM_MSG_NOTIFY`  首段正文 + `meta.index_in_conv`
//! - `STREAM_CHUNK`       增量 patch（`patch_object=1 && patch_type=1`）
//! - `CHUNK_DELTA`        纯文本快通道
//! - `SSE_REPLY_END`      结束（`end_type` 与兜底全文 `brief`）
//!
//! 其它事件一律当未知事件计数，不丢、不报错——协议变更时这是最早的信号。

use serde_json::Value;

/// 一个解析出来的事件。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Event {
    pub name: String,
    pub data: String,
}

#[derive(Default)]
pub struct Parser {
    buffer: Vec<u8>,
    event: Option<String>,
    data: Vec<String>,
}

impl Parser {
    pub fn new() -> Self {
        Self::default()
    }

    /// 喂一段字节流，返回已完成的事件。
    ///
    /// 按 `\n` 切行：SSE 的行边界是 ASCII，不会切断多字节字符，所以可以先按字节
    /// 切开再转字符串。
    pub fn feed(&mut self, chunk: &[u8]) -> Vec<Event> {
        self.buffer.extend_from_slice(chunk);
        let mut events = Vec::new();

        loop {
            let Some(index) = self.buffer.iter().position(|&b| b == b'\n') else {
                break;
            };
            let mut line: Vec<u8> = self.buffer.drain(..=index).collect();
            line.pop(); // 去掉 '\n'
            self.consume_line(&line, &mut events);
        }
        events
    }

    /// 流结束时把残留的半截事件吐出来（服务端可能不补末尾空行）。
    pub fn finish(&mut self) -> Option<Event> {
        let mut events = Vec::new();
        if !self.buffer.is_empty() {
            let leftover = std::mem::take(&mut self.buffer);
            self.consume_line(&leftover, &mut events);
        }
        self.dispatch(&mut events);
        events.into_iter().next()
    }

    fn consume_line(&mut self, line: &[u8], out: &mut Vec<Event>) {
        let mut line = line;
        if line.last() == Some(&b'\r') {
            line = &line[..line.len() - 1];
        }
        let text = String::from_utf8_lossy(line).to_string();

        if text.is_empty() {
            self.dispatch(out);
            return;
        }
        if let Some(rest) = text.strip_prefix("event:") {
            self.event = Some(rest.trim().to_string());
        } else if let Some(rest) = text.strip_prefix("data:") {
            self.data.push(rest.trim().to_string());
        }
        // 其它行（注释、id:、retry:）忽略
    }

    fn dispatch(&mut self, out: &mut Vec<Event>) {
        let Some(name) = self.event.take() else {
            self.data.clear();
            return;
        };
        if self.data.is_empty() {
            return;
        }
        out.push(Event {
            name,
            data: self.data.join("\n"),
        });
        self.data.clear();
    }
}

fn parse(data: &str) -> Option<Value> {
    serde_json::from_str(data).ok()
}

/// `SSE_ACK` → (conversation_id, section_id)
pub fn ack(data: &str) -> Option<(String, String)> {
    let value = parse(data)?;
    let conversation = value["ack_client_meta"]["conversation_id"]
        .as_str()
        .unwrap_or("")
        .to_string();
    let section = value["ack_client_meta"]["section_id"]
        .as_str()
        .unwrap_or("")
        .to_string();
    if conversation.is_empty() && section.is_empty() {
        None
    } else {
        Some((conversation, section))
    }
}

/// 消息在会话里的序号（下一轮要回传）。
pub fn message_index(data: &str) -> Option<i64> {
    parse(data)?.get("meta")?.get("index_in_conv")?.as_i64()
}

/// 取这个事件携带的正文增量（可能为空）。
pub fn text_of(name: &str, data: &str) -> String {
    let Some(value) = parse(data) else {
        return String::new();
    };
    match name {
        "STREAM_MSG_NOTIFY" => value["content"]["content_block"][0]["content"]["text_block"]["text"]
            .as_str()
            .unwrap_or("")
            .to_string(),
        "STREAM_CHUNK" => {
            let mut out = String::new();
            let Some(ops) = value["patch_op"].as_array() else {
                return out;
            };
            for op in ops {
                if op["patch_object"].as_i64() != Some(1) || op["patch_type"].as_i64() != Some(1) {
                    continue;
                }
                let Some(blocks) = op["patch_value"]["content_block"].as_array() else {
                    continue;
                };
                for block in blocks {
                    if let Some(text) = block["content"]["text_block"]["text"].as_str() {
                        out.push_str(text);
                    }
                }
            }
            out
        }
        "CHUNK_DELTA" => value["text"].as_str().unwrap_or("").to_string(),
        _ => String::new(),
    }
}

/// `SSE_REPLY_END` 的 `end_type`（1 = 正文结束）。
pub fn end_type(data: &str) -> Option<i64> {
    parse(data)?.get("end_type")?.as_i64()
}

/// `SSE_REPLY_END` 里的兜底全文（服务端有时只给这一份完整文本）。
pub fn brief(data: &str) -> Option<String> {
    let text = parse(data)?["msg_finish_attr"]["brief"]
        .as_str()
        .unwrap_or("")
        .to_string();
    if text.is_empty() {
        None
    } else {
        Some(text)
    }
}

/// `FULL_MSG_NOTIFY` 里的整条消息正文。
///
/// 结构：`message.content` 是一个**被转义的 JSON 字符串**，
/// 解析后是 content_block 数组（`block_type=10000` 为文本）。
/// 流式分片丢失时，这里是唯一能还原全文的地方。
pub fn full_message_text(data: &str) -> Option<String> {
    let value = parse(data)?;
    let content = &value["message"]["content"];
    let blocks = match content {
        Value::String(serialized) => serde_json::from_str::<Value>(serialized).ok()?,
        Value::Array(_) => content.clone(),
        _ => return None,
    };
    let mut text = String::new();
    for block in blocks.as_array()? {
        if let Some(part) = block["content"]["text_block"]["text"].as_str() {
            text.push_str(part);
        }
    }
    if text.is_empty() {
        None
    } else {
        Some(text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ACK: &str = "event: SSE_ACK\ndata: {\"ack_client_meta\":{\"conversation_id\":\"conv-1\",\"section_id\":\"sec-1\"}}\n\n";
    const NOTIFY: &str = "event: STREAM_MSG_NOTIFY\ndata: {\"meta\":{\"index_in_conv\":3},\"content\":{\"content_block\":[{\"content\":{\"text_block\":{\"text\":\"你好\"}}}]}}\n\n";
    const DELTA: &str = "event: CHUNK_DELTA\ndata: {\"text\":\"世界\"}\n\n";
    const CHUNK: &str = "event: STREAM_CHUNK\ndata: {\"patch_op\":[{\"patch_object\":1,\"patch_type\":1,\"patch_value\":{\"content_block\":[{\"content\":{\"text_block\":{\"text\":\"增量\"}}}]}}]}\n\n";
    const END: &str = "event: SSE_REPLY_END\ndata: {\"end_type\":1,\"msg_finish_attr\":{\"brief\":\"你好世界\"}}\n\n";

    #[test]
    fn parses_known_events() {
        let mut parser = Parser::new();
        let events = parser.feed(format!("{ACK}{NOTIFY}{DELTA}{CHUNK}{END}").as_bytes());
        let names: Vec<&str> = events.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(
            names,
            vec!["SSE_ACK", "STREAM_MSG_NOTIFY", "CHUNK_DELTA", "STREAM_CHUNK", "SSE_REPLY_END"]
        );
    }

    #[test]
    fn survives_arbitrary_chunk_boundaries() {
        let stream = format!("{ACK}{NOTIFY}{DELTA}{END}");
        let whole = {
            let mut parser = Parser::new();
            parser.feed(stream.as_bytes())
        };

        // 逐字节喂，结果必须一致（真实流会把一行切成很多片）
        let mut parser = Parser::new();
        let mut bytewise = Vec::new();
        for b in stream.as_bytes() {
            bytewise.extend(parser.feed(std::slice::from_ref(b)));
        }
        assert_eq!(whole, bytewise);
    }

    #[test]
    fn crlf_line_endings_are_tolerated() {
        let mut parser = Parser::new();
        let events = parser.feed(b"event: CHUNK_DELTA\r\ndata: {\"text\":\"a\"}\r\n\r\n");
        assert_eq!(events.len(), 1);
        assert_eq!(text_of(&events[0].name, &events[0].data), "a");
    }

    #[test]
    fn multi_line_data_is_joined() {
        let mut parser = Parser::new();
        let events = parser.feed(b"event: X\ndata: a\ndata: b\n\n");
        assert_eq!(events[0].data, "a\nb");
    }

    #[test]
    fn extracts_fields() {
        hit(ACK);
        assert_eq!(message_index(r#"{"meta":{"index_in_conv":3}}"#), Some(3));
        assert_eq!(end_type(r#"{"end_type":1}"#), Some(1));
        assert_eq!(brief(r#"{"msg_finish_attr":{"brief":"完整"}}"#).as_deref(), Some("完整"));
        assert_eq!(
            text_of("STREAM_CHUNK", r#"{"patch_op":[{"patch_object":1,"patch_type":1,"patch_value":{"content_block":[{"content":{"text_block":{"text":"x"}}}]}}]}"#),
            "x"
        );
        // 非 patch 的 op 忽略
        assert_eq!(
            text_of("STREAM_CHUNK", r#"{"patch_op":[{"patch_object":2,"patch_type":1,"patch_value":{"content_block":[{"content":{"text_block":{"text":"x"}}}]}}]}"#),
            ""
        );
    }

    fn hit(raw: &str) {
        let data = raw
            .lines()
            .find_map(|line| line.strip_prefix("data: "))
            .unwrap();
        assert_eq!(ack(data), Some(("conv-1".into(), "sec-1".into())));
    }

    #[test]
    fn malformed_json_is_ignored_not_panicking() {
        assert_eq!(text_of("CHUNK_DELTA", "{not json"), "");
        assert_eq!(ack("nope"), None);
        assert_eq!(end_type("[]"), None);
    }

    #[test]
    fn full_message_text_unwraps_escaped_content() {
        // 真实形状：message.content 是一个被转义的 JSON 字符串
        let data = r#"{"message":{"conversation_id":"c","content_type":9999,"content":"[{\"block_type\":10000,\"content\":{\"text_block\":{\"text\":\"收到\"}}}]"}}"#;
        assert_eq!(full_message_text(data).as_deref(), Some("收到"));
        // 也兼容 content 直接是数组的情况
        let data = r#"{"message":{"content":[{"content":{"text_block":{"text":"hi"}}}]}}"#;
        assert_eq!(full_message_text(data).as_deref(), Some("hi"));
        assert_eq!(full_message_text(r#"{"message":{}}"#), None);
    }

    #[test]
    fn end_type_sequence_is_recorded() {
        // 服务端会连发三次 SSE_REPLY_END：1=正文结束，2=推荐问，3=整流关闭
        assert_eq!(end_type(r#"{"end_type":1}"#), Some(1));
        assert_eq!(end_type(r#"{"end_type":3}"#), Some(3));
        assert_eq!(brief(r#"{"end_type":1,"msg_finish_attr":{"brief":"收到"}}"#).as_deref(), Some("收到"));
    }

    #[test]
    fn trailing_event_without_blank_line_is_flushed() {
        let mut parser = Parser::new();
        assert!(parser.feed(b"event: CHUNK_DELTA\ndata: {\"text\":\"tail\"}").is_empty());
        let last = parser.finish().expect("残留事件应被吐出");
        assert_eq!(last.name, "CHUNK_DELTA");
        assert_eq!(text_of(&last.name, &last.data), "tail");
    }
}
