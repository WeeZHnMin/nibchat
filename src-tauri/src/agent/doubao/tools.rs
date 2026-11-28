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

/// 这条链路暴露给模型的工具。
///
/// 分成两类：
/// - 只读：命中权限白名单，不弹窗
/// - 写入/命令/删除：走既有审批弹窗，逐次确认
///
/// 刻意**不**包含 `read_media_file` / `render_pdf_pages`（它们的产物是图片，
/// 而豆包这条链路没有图片通道），也不包含增删 MCP 服务（改配置，不适合让模型动）。
pub const EXPOSED: [&str; 13] = [
    "read_file",
    "list_dir",
    "search",
    "workspace_info",
    "read_binary_info",
    "read_document",
    "extract_pdf_images",
    "list_tools",
    "write_file",
    "edit_file",
    "delete_files",
    "run_command",
    "run_shell",
];

/// 一次对话里，工具结果累计回灌多少字符就收手（防止把上下文灌爆）。
pub const MAX_TOTAL_RESULT_CHARS: usize = 60_000;

/// 单条工具结果最多带多少字符。
const MAX_RESULT_CHARS: usize = 8_000;

/// 首轮注入的工具约定。要保持短——它会被塞进用户消息，占的是上下文。
pub fn manifest() -> String {
    r#"【LiteChat 本地工具约定】

你在一个本地桌面应用里工作，可以调用用户机器上的工具。需要调用时，只输出一个 ```litechat-tool 代码块，内容是一行 JSON：

```litechat-tool
{"name":"read_file","args":{"path":"README.md","offset":1,"limit":120}}
```

规则：
1. 一次可以输出多个这样的代码块，按顺序执行。
2. 代码块之外不要重复 JSON，也不要用别的语言标记。
3. 执行结果会以「工具执行结果」的形式发给你，然后你再决定下一步。
4. 不需要工具时，直接用自然语言回答，不要输出 litechat-tool 块。
5. 只能用下面列出的工具；不要用你自己的联网搜索、绘图或代码执行来代替它们。
6. 文件内容是用户隐私：只读需要的片段（用 offset/limit），一次不要超过 200 行。
7. 写文件、改文件、删除、执行命令会弹窗让用户确认。用户拒绝就不要再重试，直接说明被拒绝了。

只读工具（不会弹窗）：
- read_file(path, offset?, limit?)    读文本文件，返回带行号的内容
- list_dir(path?)                     列目录，带大小和类型
- search(pattern, path?, regex?)      搜文件内容，返回 文件:行号:内容
- workspace_info()                    当前工作目录的绝对路径
- read_binary_info(path)              看文件真实类型（大小、魔数、是否文本）
- read_document(path)                 解析 PDF / Word / Excel / 纯文本
- extract_pdf_images(path)            把 PDF 里的内嵌图片导出成文件
- list_tools()                        列出所有可用工具

需要用户确认（会弹窗）：
- write_file(path, content)           覆盖写入整个文件（不超过 2MB）
- edit_file(path, old_text, new_text) 精确替换一段原文，old_text 必须唯一匹配
- delete_files(paths[], recursive?)   删除文件或目录，不可恢复
- run_command(command, cwd?)          执行 PowerShell，30 秒超时
- run_shell(command, cwd?)            执行 cmd，30 秒超时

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
    fn manifest_lists_every_exposed_tool() {
        let text = manifest();
        for name in EXPOSED {
            assert!(
                text.contains(&format!("- {name}(")),
                "清单里漏了 {name} 的参数说明"
            );
        }
        // 必须写清格式标记，否则模型不知道用哪个围栏
        assert!(text.contains("litechat-tool"));
        // 危险工具要让模型知道会弹窗
        assert!(text.contains("需要用户确认"));
    }

    #[test]
    fn manifest_excludes_image_only_tools() {
        // 豆包链路没有图片通道，这两个工具暴露了也没用
        let text = manifest();
        assert!(!text.contains("- read_media_file("));
        assert!(!text.contains("- render_pdf_pages("));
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
