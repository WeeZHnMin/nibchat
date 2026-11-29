#[derive(Debug, PartialEq, Eq)]
pub enum Chunk {
    Text(String),

    // 工具块刚开始，界面上应该立刻出现一张「正在接收参数」的卡片
    Opened,

    // 块内已经收到的字符数（用于显示进度）
    Progress(usize),

    Block(String),
}

const FENCE: &str = "```";
const TAG: &str = "litechat-tool";

#[derive(Default)]
// 工具块必须边收边判断：先显示再删会闪，等全部收完再显示会让用户干等。
pub struct ToolFilter {
    pending: String,
    in_block: bool,
}

impl ToolFilter {
    pub fn new() -> Self {
        Self::default()
    }

    /// 当前工具块已经收到的内容（不在块内时为空）。
    pub fn buffered(&self) -> &str {
        if self.in_block {
            &self.pending
        } else {
            ""
        }
    }

    pub fn push(&mut self, chunk: &str) -> Vec<Chunk> {
        self.pending.push_str(chunk);
        let mut out = Vec::new();

        loop {
            if self.in_block {
                let Some(content_end) = find_closing_fence(&self.pending) else {
                    out.push(Chunk::Progress(self.pending.trim().chars().count()));
                    break;
                };
                let fence_start = if self.pending[content_end..].starts_with('\n') {
                    content_end + 1
                } else {
                    content_end
                };
                let Some(rel) = self.pending[fence_start..].find('\n') else {
                    out.push(Chunk::Progress(self.pending.trim().chars().count()));
                    break;
                };
                let content = self.pending[..content_end].trim().to_string();
                let end = fence_start + rel + 1;
                self.pending.drain(..end);
                self.in_block = false;
                out.push(Chunk::Block(content));
                continue;
            }

            let Some(index) = self.pending.find(FENCE) else {
                let hold = partial_fence_len(&self.pending);
                let cut = self.pending.len() - hold;
                if cut > 0 {
                    out.push(Chunk::Text(self.pending[..cut].to_string()));
                    self.pending.drain(..cut);
                }
                break;
            };

            let Some(relative_newline) = self.pending[index..].find('\n') else {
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
                out.push(Chunk::Opened);
            } else {
                out.push(Chunk::Text(self.pending[..=line_end].to_string()));
                self.pending.drain(..=line_end);
            }
        }

        out
    }

    pub fn finish(&mut self) -> Vec<Chunk> {
        let mut out = Vec::new();
        if self.in_block {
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

fn find_closing_fence(text: &str) -> Option<usize> {
    if text.starts_with(FENCE) {
        return Some(0);
    }
    text.find(&format!("\n{FENCE}"))
}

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
                _ => None,
            })
            .collect::<Vec<_>>()
            .join("")
    }

    fn blocks(chunks: &[Chunk]) -> Vec<String> {
        chunks
            .iter()
            .filter_map(|chunk| match chunk {
                Chunk::Block(block) => Some(block.clone()),
                _ => None,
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
