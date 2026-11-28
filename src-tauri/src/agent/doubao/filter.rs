//! 流式过滤器：把模型输出里的工具块「抠出来」，不显示给用户。
//!
//! 模型按约定输出：
//!
//! ````text
//! ```litechat-tool
//! {"name":"read_file","args":{"path":"README.md"}}
//! ```
//! ````
//!
//! 这段必须**边收边判断**：块内容不能先显示再删除（会闪），也不能等到整段结束
//! 才显示（用户会长时间看不到字）。所以这里是一个四态状态机：
//!
//! 正常文本 → 遇到 ```litechat-tool → 缓冲（不吐字）→ 遇到结束围栏 → 交出块内容
//!
//! 普通代码块（```python 之类）原样放行，不受影响。

/// 过滤后交给调用方的东西。
#[derive(Debug, PartialEq, Eq)]
pub enum Chunk {
    /// 可以立刻显示给用户的正文
    Text(String),
    /// 一个工具块的内容（不含围栏），交给上层解析 JSON
    Block(String),
}

const FENCE: &str = "```";
const TAG: &str = "litechat-tool";

#[derive(Default)]
pub struct ToolFilter {
    pending: String,
    in_block: bool,
}

impl ToolFilter {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn push(&mut self, chunk: &str) -> Vec<Chunk> {
        self.pending.push_str(chunk);
        let mut out = Vec::new();

        loop {
            if self.in_block {
                let Some(content_end) = find_closing_fence(&self.pending) else {
                    break; // 还没等到结束围栏，继续攒着
                };
                let fence_start = if self.pending[content_end..].starts_with('\n') {
                    content_end + 1
                } else {
                    content_end
                };
                let Some(rel) = self.pending[fence_start..].find('\n') else {
                    break; // 围栏行还没收全
                };
                let content = self.pending[..content_end].trim().to_string();
                let end = fence_start + rel + 1;
                self.pending.drain(..end);
                self.in_block = false;
                out.push(Chunk::Block(content));
                continue;
            }

            let Some(index) = self.pending.find(FENCE) else {
                // 没有围栏：把可能是「半个围栏」的尾巴留下，其余当正文吐出去
                let hold = partial_fence_len(&self.pending);
                let cut = self.pending.len() - hold;
                if cut > 0 {
                    out.push(Chunk::Text(self.pending[..cut].to_string()));
                    self.pending.drain(..cut);
                }
                break;
            };

            // 围栏要连行尾一起看，才能判断是工具块还是普通代码块
            let Some(relative_newline) = self.pending[index..].find('\n') else {
                // 围栏行还没收全：先把围栏之前的正文放出去，别让用户干等
                if index > 0 {
                    out.push(Chunk::Text(self.pending[..index].to_string()));
                    self.pending.drain(..index);
                }
                break;
            };
            let line_end = index + relative_newline;
            let info = self.pending[index + FENCE.len()..line_end]
                .trim()
                .to_ascii_lowercase();

            if info.starts_with(TAG) {
                if index > 0 {
                    out.push(Chunk::Text(self.pending[..index].to_string()));
                }
                self.pending.drain(..line_end + 1);
                self.in_block = true;
            } else {
                // 普通代码块：把这一行原样放行，继续找下一个围栏
                out.push(Chunk::Text(self.pending[..=line_end].to_string()));
                self.pending.drain(..=line_end);
            }
        }

        out
    }

    /// 流结束时收尾：没闭合的工具块原样还给用户，别把内容吞掉。
    pub fn finish(&mut self) -> Vec<Chunk> {
        let mut out = Vec::new();
        if self.in_block {
            // 流可能在结束围栏之后立刻断掉，末尾没有换行：这里宽容地再找一次
            if let Some(content_end) = find_closing_fence(&self.pending) {
                let content = self.pending[..content_end].trim().to_string();
                let fence_start = if self.pending[content_end..].starts_with('\n') {
                    content_end + 1
                } else {
                    content_end
                };
                let tail = self
                    .pending
                    .get(fence_start + FENCE.len()..)
                    .unwrap_or("")
                    .split_once('\n')
                    .map(|(_, tail)| tail.to_string())
                    .unwrap_or_default();
                self.pending.clear();
                self.in_block = false;
                out.push(Chunk::Block(content));
                if !tail.is_empty() {
                    out.push(Chunk::Text(tail));
                }
                return out;
            }
            let raw = std::mem::take(&mut self.pending);
            if !raw.trim().is_empty() {
                out.push(Chunk::Text(format!("{FENCE}{TAG}\n{}", raw.trim_end())));
            }
            self.in_block = false;
        } else if !self.pending.is_empty() {
            out.push(Chunk::Text(std::mem::take(&mut self.pending)));
        }
        out
    }
}

/// 找结束围栏，返回「块内容到此为止」的位置：
/// 行首 ``` 的情况返回前一个 `\n` 的下标，紧贴开头的情况返回 0。
fn find_closing_fence(text: &str) -> Option<usize> {
    if text.starts_with(FENCE) {
        return Some(0);
    }
    text.find(&format!("\n{FENCE}"))
}

/// 结尾有几个反引号（最多 3 个），这几个先不放出去。
fn partial_fence_len(text: &str) -> usize {
    let bytes = text.as_bytes();
    let mut count = 0;
    while count < FENCE.len() && bytes.len() > count && bytes[bytes.len() - 1 - count] == b'`' {
        count += 1;
    }
    count
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(parts: &[&str]) -> Vec<Chunk> {
        let mut filter = ToolFilter::new();
        let mut out = Vec::new();
        for part in parts {
            out.extend(filter.push(part));
        }
        out.extend(filter.finish());
        out
    }

    fn texts(chunks: &[Chunk]) -> String {
        chunks
            .iter()
            .filter_map(|chunk| match chunk {
                Chunk::Text(text) => Some(text.as_str()),
                Chunk::Block(_) => None,
            })
            .collect::<Vec<_>>()
            .join("")
    }

    fn blocks(chunks: &[Chunk]) -> Vec<String> {
        chunks
            .iter()
            .filter_map(|chunk| match chunk {
                Chunk::Block(block) => Some(block.clone()),
                Chunk::Text(_) => None,
            })
            .collect()
    }

    #[test]
    fn plain_text_passes_through_unchanged() {
        let out = run(&["你好", "，", "世界"]);
        assert_eq!(texts(&out), "你好，世界");
        assert!(blocks(&out).is_empty());
    }

    #[test]
    fn extracts_one_tool_block_and_keeps_surrounding_text() {
        let out = run(&[
            "我先看下文件。\n",
            "```litechat-tool\n{\"name\":\"read_file\",\"args\":{\"path\":\"a\"}}\n```\n",
            "看完了。",
        ]);
        assert_eq!(texts(&out), "我先看下文件。\n看完了。");
        assert_eq!(
            blocks(&out),
            vec![r#"{"name":"read_file","args":{"path":"a"}}"#.to_string()]
        );
    }

    #[test]
    fn normal_code_block_is_not_intercepted() {
        let source = "示例：\n```python\nprint(1)\n```\n结束";
        let out = run(&[source]);
        assert_eq!(texts(&out), source);
        assert!(blocks(&out).is_empty());
    }

    #[test]
    fn two_blocks_in_one_reply() {
        let out = run(&[
            "```litechat-tool\n{\"name\":\"a\"}\n```\n",
            "中间",
            "\n```litechat-tool\n{\"name\":\"b\"}\n```",
        ]);
        assert_eq!(blocks(&out), vec!["{\"name\":\"a\"}", "{\"name\":\"b\"}"]);
        assert_eq!(texts(&out), "中间\n");
    }

    #[test]
    fn survives_byte_by_byte_streaming() {
        let stream = "开头\n```litechat-tool\n{\"name\":\"read_file\"}\n```\n结尾";
        let whole = run(&[stream]);

        let mut filter = ToolFilter::new();
        let mut bytewise = Vec::new();
        for ch in stream.chars() {
            bytewise.extend(filter.push(&ch.to_string()));
        }
        bytewise.extend(filter.finish());

        // 分片粒度会不同，但「正文内容」与「工具块」必须完全一致
        assert_eq!(texts(&whole), texts(&bytewise), "正文被切碎了");
        assert_eq!(blocks(&whole), blocks(&bytewise));
        assert_eq!(texts(&whole), "开头\n结尾");
    }

    #[test]
    fn unfinished_block_is_returned_as_text() {
        let out = run(&["看这里：\n```litechat-tool\n{\"name\":\"read_file\""]);
        assert!(blocks(&out).is_empty());
        let text = texts(&out);
        assert!(text.contains("未") || text.contains("read_file"), "不能吞掉内容：{text}");
    }

    #[test]
    fn trailing_backticks_are_held_until_decidable() {
        let mut filter = ToolFilter::new();
        // 结尾是一个反引号：先不吐，等下一个 chunk 决定
        let first = filter.push("代码 `");
        assert_eq!(texts(&first), "代码 ");
        let second = filter.push("x` 结束");
        assert_eq!(texts(&second), "`x` 结束");
    }

    #[test]
    fn block_at_very_start() {
        let out = run(&["```litechat-tool\n{\"name\":\"x\"}\n```"]);
        assert_eq!(texts(&out), "");
        assert_eq!(blocks(&out), vec!["{\"name\":\"x\"}"]);
    }

    #[test]
    fn empty_block_is_reported_as_empty_string() {
        let out = run(&["```litechat-tool\n```\n"]);
        assert_eq!(blocks(&out), vec![String::new()]);
    }
}
