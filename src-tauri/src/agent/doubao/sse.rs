use base64::Engine as _;
use serde_json::Value;

pub const BLOCK_THINKING: i64 = 10040;

/// 生成 / 编辑图片的 block（`content.creation_block`）。
pub const BLOCK_CREATION: i64 = 2074;

/// 生成歌曲：`lyrics_to_songs_music_block`。
pub const BLOCK_MUSIC: i64 = 10075;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlockDelta {
    pub block_type: i64,
    pub block_id: String,
    pub parent_id: String,
    pub text: String,
}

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

    pub fn feed(&mut self, chunk: &[u8]) -> Vec<Event> {
        self.buffer.extend_from_slice(chunk);
        let mut events = Vec::new();

        loop {
            let Some(index) = self.buffer.iter().position(|&b| b == b'\n') else {
                break;
            };
            let mut line: Vec<u8> = self.buffer.drain(..=index).collect();
            line.pop();
            self.consume_line(&line, &mut events);
        }
        events
    }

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

pub fn message_index(data: &str) -> Option<i64> {
    parse(data)?.get("meta")?.get("index_in_conv")?.as_i64()
}

/// 豆包在卡片类内容旁边会带一个纯占位文本块，形如「[卡片]」。
///
/// 网页端拿它渲染卡片；我们这边卡片由 2074（生成图）和 10075（歌曲）单独处理，
/// 这段占位留着就会在图片或歌曲下方多出一行字。
///
/// 只认「整块就是一个方括号占位」的极短文本，正文里正常出现的方括号不受影响。
fn is_placeholder_text(text: &str) -> bool {
    let trimmed = text.trim();
    if trimmed.chars().count() > 12 {
        return false;
    }
    let Some(inner) = trimmed.strip_prefix('[').and_then(|rest| rest.strip_suffix(']')) else {
        return false;
    };
    matches!(
        inner,
        "卡片" | "图片" | "图像" | "视频" | "音乐" | "歌曲" | "文件" | "附件" | "链接" | "网页"
    )
}

pub fn block_deltas(name: &str, data: &str) -> Vec<BlockDelta> {
    let Some(value) = parse(data) else {
        return Vec::new();
    };
    let mut out = Vec::new();

    let mut push_blocks = |blocks: &Vec<Value>| {
        for block in blocks {
            let block_type = block["block_type"].as_i64().unwrap_or(0);
            // 识别过的类型：10000 文本 / 10040 思考 / 10101 引用 / 10052 附件 / 2074 生成图。
            // 其余类型打出来，用于确认音乐、图片等新技能的 block 结构。
            // 要开 `NIBCHAT_DOUBAO_DEBUG=1` 才打——原文有 1200 字符，常开会刷屏。
            if !matches!(block_type, 10000 | 10040 | 10101 | 10052 | 2074)
                && std::env::var("NIBCHAT_DOUBAO_DEBUG").is_ok()
            {
                let raw = block.to_string();
                let brief: String = raw.chars().take(1200).collect();
                eprintln!("[doubao-sse] 未识别 block_type={block_type} 原文: {brief}");
            }
            let text = block["content"]["text_block"]["text"]
                .as_str()
                .or_else(|| block["content"]["thinking_block"]["text"].as_str())
                .unwrap_or("");
            // 卡片类内容豆包会额外带一个纯占位文本块，卡片本身由 2074/10075 单独处理。
            if block_type == 10000 && is_placeholder_text(text) {
                continue;
            }
            out.push(BlockDelta {
                block_type,
                block_id: block["block_id"].as_str().unwrap_or("").to_string(),
                parent_id: block["parent_id"].as_str().unwrap_or("").to_string(),
                text: text.to_string(),
            });
        }
    };

    match name {
        "STREAM_MSG_NOTIFY" => {
            if let Some(blocks) = value["content"]["content_block"].as_array() {
                push_blocks(blocks);
            }
        }
        "STREAM_CHUNK" => {
            if let Some(ops) = value["patch_op"].as_array() {
                for op in ops {
                    if op["patch_object"].as_i64() != Some(1)
                        || op["patch_type"].as_i64() != Some(1)
                    {
                        continue;
                    }
                    if let Some(blocks) = op["patch_value"]["content_block"].as_array() {
                        push_blocks(blocks);
                    }
                }
            }
        }
        _ => {}
    }
    out
}

pub fn chunk_delta_text(data: &str) -> Option<String> {
    let value = parse(data)?;
    let text = value["text"].as_str().unwrap_or("");
    if text.is_empty() {
        None
    } else {
        Some(text.to_string())
    }
}

/// 一条网页引用（来自服务端的 `search_query_result_block`）。
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Citation {
    pub id: i64,
    pub title: String,
    pub url: String,
}

/// 从事件里捞出这次搜索的引用列表。多个 patch 会重复下发，调用方去重。
pub fn citations_of(name: &str, data: &str) -> Vec<Citation> {
    let Some(value) = parse(data) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let mut scan = |blocks: &Vec<Value>| {
        for block in blocks {
            let Some(cards) = block["content"]["search_query_result_block"]["results"].as_array()
            else {
                continue;
            };
            for (index, card) in cards.iter().enumerate() {
                let node = &card["text_card"];
                let url = node["url"].as_str().unwrap_or("");
                if !url.starts_with("http") {
                    continue;
                }
                out.push(Citation {
                    id: node["index"].as_i64().unwrap_or(index as i64 + 1),
                    title: node["title"].as_str().unwrap_or("").to_string(),
                    url: url.to_string(),
                });
            }
        }
    };

    match name {
        "STREAM_MSG_NOTIFY" => {
            if let Some(blocks) = value["content"]["content_block"].as_array() {
                scan(blocks);
            }
        }
        "STREAM_CHUNK" => {
            if let Some(ops) = value["patch_op"].as_array() {
                for op in ops {
                    if op["patch_object"].as_i64() != Some(1)
                        || op["patch_type"].as_i64() != Some(1)
                    {
                        continue;
                    }
                    if let Some(blocks) = op["patch_value"]["content_block"].as_array() {
                        scan(blocks);
                    }
                }
            }
        }
        _ => {}
    }
    out
}

/// 豆包生成的歌曲（`block_type: 10075` 的 `lyrics_to_songs_music_block`）。
///
/// 分两段到达：先只有 `title` + `unique_task_id`，后续 patch 才补上 `lyric`、
/// `cover` 和 `video_model`。没有 `video_model` 说明还在生成，不能当失败。
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MusicTrack {
    pub title: String,
    pub lyric: String,
    /// 封面图地址（512x512）。
    pub cover: String,
    /// 视频 ID，同时用作落盘文件名。
    pub video_id: String,
    /// 已解码的下载地址。网页版把它 base64 编在 `main_url` 里。
    pub url: String,
    /// 时长（秒）。
    pub duration: i64,
}

/// 从事件里捞出这次出现的歌曲。
///
/// 字段分批到达，所以不要求 `video_model` 存在；空字段交给调用方按
/// `video_id` 合并，否则最后一次 patch 不带 cover 会把前面的封面冲掉。
pub fn music_tracks(name: &str, data: &str) -> Vec<MusicTrack> {
    let Some(value) = parse(data) else {
        return Vec::new();
    };
    let mut out = Vec::new();

    let mut scan = |blocks: &Vec<Value>| {
        for block in blocks {
            if block["block_type"].as_i64() != Some(BLOCK_MUSIC) {
                continue;
            }
            let Some(contents) = block["content"]["lyrics_to_songs_music_block"]
                ["lyrics_to_songs_music_content"]
                .as_object()
            else {
                continue;
            };
            for item in contents.values() {
                let title = item["title"].as_str().unwrap_or("");
                if title.is_empty() {
                    // 连标题都没有的帧没有信息量。
                    continue;
                }

                // 下载地址藏在 video_model 里，且 main_url 是 base64。
                let video_model = item["video_model"].as_str().unwrap_or("");
                let mut video_id = item["vid"].as_str().unwrap_or("").to_string();
                let mut url = String::new();
                let mut duration = 0i64;
                if !video_model.is_empty() {
                    if let Ok(model) = serde_json::from_str::<Value>(video_model) {
                        if video_id.is_empty() {
                            video_id = model["video_id"].as_str().unwrap_or("").to_string();
                        }
                        duration = model["video_duration"].as_i64().unwrap_or(0);
                        if let Some(main_url) = model["video_list"]["video_1"]["main_url"].as_str() {
                            if let Ok(bytes) =
                                base64::engine::general_purpose::STANDARD.decode(main_url)
                            {
                                if let Ok(decoded) = String::from_utf8(bytes) {
                                    url = decoded;
                                }
                            }
                        }
                    }
                }

                out.push(MusicTrack {
                    title: title.to_string(),
                    lyric: item["lyric"].as_str().unwrap_or("").to_string(),
                    cover: item["cover"]["image_thumb"]["url"]
                        .as_str()
                        .unwrap_or("")
                        .to_string(),
                    video_id,
                    url,
                    duration,
                });
            }
        }
    };

    match name {
        "STREAM_MSG_NOTIFY" => {
            if let Some(blocks) = value["content"]["content_block"].as_array() {
                scan(blocks);
            }
        }
        "STREAM_CHUNK" => {
            if let Some(ops) = value["patch_op"].as_array() {
                for op in ops {
                    if op["patch_object"].as_i64() != Some(1)
                        || op["patch_type"].as_i64() != Some(2)
                    {
                        continue;
                    }
                    if let Some(blocks) = op["patch_value"]["content_block"].as_array() {
                        scan(blocks);
                    }
                }
            }
        }
        _ => {}
    }
    out
}

/// 豆包生成 / 编辑出来的图片（`block_type: 2074` 的 `creation_block`）。
///
/// 生成分两段：先一个只有 `placeholder` 的 block（有宽高、没有 `key`），
/// 十几秒后才补上真实的 `image.key` 和下载地址。
///
/// 两段都往外发：第一段让前端先把占位卡片画出来（带上宽高比），第二段换成真图。
/// 去重标识统一用 `creation.id`——它在两段里都一样，图还没出来时也有值。
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CreationImage {
    /// 这次生成任务的 id，两段共用，拿它去重。
    pub id: String,
    /// TOS 永久对象键（落盘文件名用）。占位阶段为空。
    pub file_key: String,
    /// 已签名、可下载的地址。占位阶段为空。
    pub url: String,
    pub width: i64,
    pub height: i64,
    pub format: String,
    /// 还在生成：只有尺寸，没有图。
    pub pending: bool,
}

/// 从事件里捞出这次新出现的图片。
///
/// 只认已经有 `image.key` 的：placeholder 阶段宽高有了但图还没有，塞给前端只会得到破图。
pub fn creation_images(name: &str, data: &str) -> Vec<CreationImage> {
    let Some(value) = parse(data) else {
        return Vec::new();
    };
    let mut out = Vec::new();

    let mut scan = |blocks: &Vec<Value>| {
        for block in blocks {
            if block["block_type"].as_i64() != Some(BLOCK_CREATION) {
                continue;
            }
            let Some(creations) = block["content"]["creation_block"]["creations"].as_array() else {
                continue;
            };
            for creation in creations {
                let id = creation["id"].as_str().unwrap_or("");
                if id.is_empty() {
                    continue;
                }
                let image = &creation["image"];
                let key = image["key"].as_str().unwrap_or("");

                // 还没有图：先把尺寸交出去，前端据此画占位卡片。
                if key.is_empty() || image["status"].as_i64().unwrap_or(0) < 2 {
                    let placeholder = &image["placeholder"];
                    let width = placeholder["width"].as_i64().unwrap_or(0);
                    let height = placeholder["height"].as_i64().unwrap_or(0);
                    if width <= 0 || height <= 0 {
                        continue;
                    }
                    out.push(CreationImage {
                        id: id.to_string(),
                        file_key: String::new(),
                        url: String::new(),
                        width,
                        height,
                        format: "png".to_string(),
                        pending: true,
                    });
                    continue;
                }
                // 同一张图有多个变体，按质量降级取：
                //   image_ori_raw     无水印原图（实测 4.79MB）
                //   image_ori         带水印原图
                //   image_preview     同 ori
                //   image_thumb       缩略图（实测 133KB，差 37 倍）
                // 原来取的是 thumb，存下来是糊的。
                let pick = |field: &str| -> Option<(&str, i64, i64)> {
                    let node = &image[field];
                    let url = node["url"].as_str().filter(|u| !u.is_empty())?;
                    Some((
                        url,
                        node["width"].as_i64().unwrap_or(0),
                        node["height"].as_i64().unwrap_or(0),
                    ))
                };
                let Some((url, width, height)) = pick("image_ori_raw")
                    .or_else(|| pick("image_ori"))
                    .or_else(|| pick("image_preview"))
                    .or_else(|| pick("image_thumb"))
                else {
                    continue;
                };
                out.push(CreationImage {
                    id: id.to_string(),
                    file_key: key.to_string(),
                    url: url.to_string(),
                    width,
                    height,
                    // URL 模板后缀是 .png，`key` 却是 .jpeg；以模板为准。
                    format: "png".to_string(),
                    pending: false,
                });
            }
        }
    };

    match name {
        "STREAM_MSG_NOTIFY" => {
            if let Some(blocks) = value["content"]["content_block"].as_array() {
                scan(blocks);
            }
        }
        "STREAM_CHUNK" => {
            if let Some(ops) = value["patch_op"].as_array() {
                for op in ops {
                    if op["patch_object"].as_i64() != Some(1)
                        || op["patch_type"].as_i64() != Some(1)
                    {
                        continue;
                    }
                    if let Some(blocks) = op["patch_value"]["content_block"].as_array() {
                        scan(blocks);
                    }
                }
            }
        }
        _ => {}
    }

    out
}

pub fn end_type(data: &str) -> Option<i64> {
    parse(data)?.get("end_type")?.as_i64()
}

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
        assert_eq!(chunk_delta_text(&events[0].data).as_deref(), Some("a"));
    }

    #[test]
    fn multi_line_data_is_joined() {
        let mut parser = Parser::new();
        let events = parser.feed(b"event: X\ndata: a\ndata: b\n\n");
        assert_eq!(events[0].data, "a\nb");
    }

    #[test]
    fn card_placeholder_is_dropped() {
        // 生成图片时豆包会在图片块旁边带一个「[卡片]」文本块，网页端拿它画卡片。
        let data = r#"{"patch_op":[{"patch_object":1,"patch_type":1,"patch_value":{"content_block":[{"block_type":10000,"block_id":"a1","content":{"text_block":{"text":"[卡片]"}}}]}}]}"#;
        assert!(block_deltas("STREAM_CHUNK", data).is_empty());
    }

    #[test]
    fn normal_text_kept_even_with_brackets() {
        assert_eq!(
            block_deltas("STREAM_MSG_NOTIFY", r#"{"content":{"content_block":[{"block_type":10000,"content":{"text_block":{"text":"参见 [1] 和 [附录]"}}}]}}"#).len(),
            1,
            "正文里的方括号不该被当成占位"
        );
    }

    #[test]
    fn placeholder_detection_is_narrow() {
        assert!(is_placeholder_text("[卡片]"));
        assert!(is_placeholder_text("  [图片]  "));
        assert!(is_placeholder_text("[音乐]"));
        assert!(!is_placeholder_text("[1]"), "数字引用不算占位");
        assert!(!is_placeholder_text("这不是占位"));
        assert!(!is_placeholder_text("[卡片]但是后面还有正文"));
        assert!(!is_placeholder_text(""));
    }

    fn block(block_type: i64, block_id: &str, parent_id: &str, text: &str) -> BlockDelta {
        BlockDelta {
            block_type,
            block_id: block_id.into(),
            parent_id: parent_id.into(),
            text: text.into(),
        }
    }

    #[test]
    fn extracts_fields() {
        hit(ACK);
        assert_eq!(message_index(r#"{"meta":{"index_in_conv":3}}"#), Some(3));
        assert_eq!(end_type(r#"{"end_type":1}"#), Some(1));
        assert_eq!(brief(r#"{"msg_finish_attr":{"brief":"完整"}}"#).as_deref(), Some("完整"));

        assert_eq!(
            block_deltas("STREAM_CHUNK", r#"{"patch_op":[{"patch_object":1,"patch_type":1,"patch_value":{"content_block":[{"block_type":10000,"child":"x","content":{"text_block":{"text":"x"}}}]}}]}"#),
            vec![block(10000, "", "", "x")]
        );

        assert!(block_deltas("STREAM_CHUNK", r#"{"patch_op":[{"patch_object":2,"patch_type":1,"patch_value":{"content_block":[{"block_type":10000,"content":{"text_block":{"text":"x"}}}]}}]}"#).is_empty());
    }

    #[test]
    fn thinking_blocks_carry_ids_and_parents() {
        let thinking = r#"{"content":{"content_block":[{"block_type":10040,"block_id":"t1","content":{"thinking_block":{"streaming_title":"正在思考"}}}]}}"#;
        assert_eq!(
            block_deltas("STREAM_MSG_NOTIFY", thinking),
            vec![block(10040, "t1", "", "")]
        );

        let nested = r#"{"patch_op":[{"patch_object":1,"patch_type":1,"patch_value":{"content_block":[{"block_type":10000,"block_id":"t2","parent_id":"t1","content":{"text_block":{"text":"先算脚数"}}}]}}]}"#;
        assert_eq!(
            block_deltas("STREAM_CHUNK", nested),
            vec![block(10000, "t2", "t1", "先算脚数")]
        );

        let answer = r#"{"patch_op":[{"patch_object":1,"patch_type":1,"patch_value":{"content_block":[{"block_type":10000,"block_id":"a1","parent_id":"","content":{"text_block":{"text":"答案"}}}]}}]}"#;
        assert_eq!(
            block_deltas("STREAM_CHUNK", answer),
            vec![block(10000, "a1", "", "答案")]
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
    fn parses_search_citations() {
        let data = r#"{"patch_op":[{"patch_object":1,"patch_type":1,"patch_value":{"content_block":[{"block_type":10101,"content":{"search_query_result_block":{"summary":"参考 2 篇资料","queries":["豆包"],"results":[{"text_card":{"id":1,"title":"豆包官网","url":"https://www.doubao.com/","index":1}},{"text_card":{"id":2,"title":"下载页","url":"https://www.doubao.com/download/pc","index":2}},{"text_card":{"title":"没链接","index":3}}]}}}]}}]}"#;
        assert_eq!(
            citations_of("STREAM_CHUNK", data),
            vec![
                Citation {
                    id: 1,
                    title: "豆包官网".into(),
                    url: "https://www.doubao.com/".into()
                },
                Citation {
                    id: 2,
                    title: "下载页".into(),
                    url: "https://www.doubao.com/download/pc".into()
                },
            ]
        );
        assert!(citations_of("STREAM_CHUNK", r#"{"patch_op":[]}"#).is_empty());
        assert!(citations_of("CHUNK_DELTA", r#"{"text":"x"}"#).is_empty());
    }

    #[test]
    fn malformed_json_is_ignored_not_panicking() {
        assert_eq!(chunk_delta_text("{not json"), None);
        assert_eq!(chunk_delta_text(r#"{"text":""}"#), None);
        assert!(block_deltas("STREAM_CHUNK", "{not json").is_empty());
        assert_eq!(ack("nope"), None);
        assert_eq!(end_type("[]"), None);
    }

    #[test]
    fn full_message_text_unwraps_escaped_content() {
        let data = r#"{"message":{"conversation_id":"c","content_type":9999,"content":"[{\"block_type\":10000,\"content\":{\"text_block\":{\"text\":\"收到\"}}}]"}}"#;
        assert_eq!(full_message_text(data).as_deref(), Some("收到"));

        let data = r#"{"message":{"content":[{"content":{"text_block":{"text":"hi"}}}]}}"#;
        assert_eq!(full_message_text(data).as_deref(), Some("hi"));
        assert_eq!(full_message_text(r#"{"message":{}}"#), None);
    }

    #[test]
    fn end_type_sequence_is_recorded() {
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
        assert_eq!(chunk_delta_text(&last.data).as_deref(), Some("tail"));
    }
}
