//! 工具协议：清单、解析、结果回灌。
//!
//! 网页协议没有 tool_calls，所以「模型调用本地工具」只能靠约定格式的文本。
//! 这一层负责三件事：
//! 1. 首轮把工具清单注入用户消息（协议没有 system 角色）
//! 2. 把模型吐出的块解析成 `Intent`
//! 3. 把执行结果拼成「下一条用户消息」，让多轮循环能接上

use serde_json::{json, Value};

/// 内置工具的服务名（与 `McpManager` 里的保持一致）。
pub const SERVER: &str = "shell";

/// v1 只放只读工具：全都命中权限白名单，不需要弹审批，先把闭环跑通。
pub const READ_ONLY: [&str; 4] = ["read_file", "list_dir", "search", "read_document"];

/// 单条工具结果最多带多少字符（防止一次把整个仓库倒进上下文）。
const MAX_RESULT_CHARS: usize = 8_000;

/// 首轮注入的工具约定。要保持短——它会被塞进用户消息，占的是上下文。
pub fn manifest() -> String {
    r#"【LiteChat 本地工具约定】

你在一个本地桌面应用里工作，可以调用用户机器上的只读工具。需要调用时，只输出一个 ```litechat-tool 代码块，内容是一行 JSON：

```litechat-tool
{"name":"read_file","args":{"path":"README.md","offset":1,"limit":120}}
```

规则：
1. 一次可以输出多个这样的代码块，按顺序执行。
2. 代码块之外不要重复 JSON，也不要用别的语言标记。
3. 执行结果会以「工具执行结果」的形式发给你，然后你再决定下一步。
4. 不需要工具时，直接用自然语言回答，不要输出 litechat-tool 块。
5. 只能用下面四个工具；不要用你自己的联网搜索、绘图或代码执行来代替它们。
6. 文件内容是用户隐私：只读需要的片段（用 offset/limit），一次不要超过 200 行。

可用工具：
- read_file(path, offset?, limit?)  读文本文件，返回带行号的内容
- list_dir(path?)                   列出目录
- search(pattern, path?, regex?)    按关键字或正则搜索文件内容
- read_document(path)               解析 PDF / Excel / Word / 纯文本

如果你已经能直接回答，就不要再调用工具。"#
        .to_string()
}

/// 后续轮次的短提醒（每轮都带，防止模型忘记格式）。
pub fn reminder() -> &'static str {
    "（继续：需要工具就输出 litechat-tool 块；否则直接给出最终回答。）"
}

/// 一个解析出来的工具调用。
#[derive(Debug, Clone, PartialEq)]
pub struct Intent {
    pub name: String,
    pub args: Value,
}

impl Intent {
    pub fn args_text(&self) -> String {
        self.args.to_string()
    }
}

/// 解析一个块的内容。宽松一点：`name`/`tool`、`args`/`arguments` 都认。
pub fn parse(block: &str) -> Result<Intent, String> {
    let trimmed = block.trim();
    if trimmed.is_empty() {
        return Err("工具块是空的".into());
    }
    let value: Value =
        serde_json::from_str(trimmed).map_err(|error| format!("工具块不是合法 JSON：{error}"))?;

    let name = value
        .get("name")
        .or_else(|| value.get("tool"))
        .and_then(|item| item.as_str())
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .ok_or_else(|| "工具块缺少 name".to_string())?
        .to_string();

    let args = value
        .get("args")
        .or_else(|| value.get("arguments"))
        .cloned()
        .unwrap_or_else(|| json!({}));
    if !args.is_object() {
        return Err("args 必须是对象".into());
    }
    Ok(Intent { name, args })
}

/// 把结果拼成下一条用户消息。
pub fn format_results(results: &[(String, String)]) -> String {
    let total = results.len();
    let mut out = String::from("【工具执行结果】");
    for (index, (name, output)) in results.iter().enumerate() {
        out.push_str(&format!(
            "\n\n〔{}/{}〕{}\n{}",
            index + 1,
            total,
            name,
            truncate(output, MAX_RESULT_CHARS)
        ));
    }
    out.push('\n');
    out.push('\n');
    out.push_str(reminder());
    out
}

/// 按字符截断（避免从中间切开中文）。
pub fn truncate(text: &str, limit: usize) -> String {
    if text.chars().count() <= limit {
        return text.to_string();
    }
    let kept: String = text.chars().take(limit).collect();
    format!("{kept}\n…（已截断）")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn manifest_lists_every_allowed_tool() {
        let text = manifest();
        for name in READ_ONLY {
            assert!(text.contains(name), "清单里漏了 {name}");
        }
        // 必须写清格式标记，否则模型不知道用哪个围栏
        assert!(text.contains("litechat-tool"));
    }

    #[test]
    fn parses_canonical_block() {
        let intent = parse(r#"{"name":"read_file","args":{"path":"a.txt"}}"#).unwrap();
        assert_eq!(intent.name, "read_file");
        assert_eq!(intent.args["path"], "a.txt");
    }

    #[test]
    fn parses_lenient_aliases() {
        let intent = parse(r#"{"tool":"list_dir","arguments":{"path":"src"}}"#).unwrap();
        assert_eq!(intent.name, "list_dir");
        assert_eq!(intent.args["path"], "src");
    }

    #[test]
    fn missing_args_defaults_to_empty_object() {
        let intent = parse(r#"{"name":"workspace_info"}"#).unwrap();
        assert_eq!(intent.args, json!({}));
    }

    #[test]
    fn rejects_malformed_blocks() {
        assert!(parse("").is_err());
        assert!(parse("not json").is_err());
        assert!(parse(r#"{"args":{}}"#).is_err());
        assert!(parse(r#"{"name":""}"#).is_err());
        assert!(parse(r#"{"name":"x","args":[1,2]}"#).is_err());
    }

    #[test]
    fn result_block_is_readable_by_the_model() {
        let text = format_results(&[
            ("read_file".into(), "1\tuse std;\n2\t".into()),
            ("list_dir".into(), "a.txt\nb.rs".into()),
        ]);
        assert!(text.starts_with("【工具执行结果】"));
        assert!(text.contains("〔1/2〕read_file"));
        assert!(text.contains("〔2/2〕list_dir"));
        assert!(text.contains("use std;"));
        assert!(text.trim_end().ends_with(reminder()));
    }

    #[test]
    fn long_results_are_truncated_by_chars() {
        let long = "中".repeat(9_000);
        let text = truncate(&long, MAX_RESULT_CHARS);
        assert!(text.starts_with("中中"));
        assert!(text.ends_with("（已截断）"));
        let short = truncate("abc", 10);
        assert_eq!(short, "abc");
    }
}
