use serde_json::{json, Value};

pub const SERVER: &str = "shell";

/// 提示词里列出的工具。仅用于生成清单文字与测试，权限判断以运行时工具表为准。
#[cfg(test)]
pub const EXPOSED: [&str; 40] = [
    "read_file",
    "read_files",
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
    "task_status",
    "stop_task",
    // 与 OpenAI 链路一视同仁：图片类工具靠 MediaSink 把图交给下一轮，
    // 豆包没有 image_url 通道，但会在下一轮把它们上传成 attachment。
    "read_media_files",
    "render_pdf_pages",
    "add_mcp_server",
    "remove_mcp_server",
    "web_search",
    "web_fetch",
    "web_map",
    "web_crawl",
    "memory_list",
    "memory_save",
    "memory_update",
    "memory_delete",
    "rag_search",
    "rag_create_document",
    "rag_list_documents",
    "rag_get_document",
    "rag_update_document",
    "rag_delete_document",
    "rag_get_document_chunks",
    "rag_preview_chunks",
    "rag_stats",
    "rag_storage",
    "rag_get_job",
    "rag_list_jobs",
];

pub const MAX_TOTAL_RESULT_CHARS: usize = 60_000;

/// 单条结果不再单独截断：工具层已经按 output_limit 处理过。
/// 这里只留一个总预算，防止一轮里堆满十几个大输出把上下文撑爆。
pub const MAX_RESULT_CHARS: usize = 60_000;

pub fn manifest() -> String {
    r#"【NibChat 工具约定】

你在 NibChat 桌面客户端里和用户对话。你原有的能力都照常使用——联网搜索、查资料、画图、写代码都没问题，该联网就联网。引用网页写成 [标题](https://…)。不要为了展示图片去下载文件或执行命令。

另外，用户还授权你操作他这台机器上的文件。需要读文件、搜代码、改文件、执行命令时，只输出一个 ```nibchat-tool 代码块，内容是一行 JSON：

```nibchat-tool
{"name":"read_file","args":{"path":"README.md","offset":1,"limit":120}}
```

规则：
1. 一次可以输出多个这样的代码块，按顺序执行。
2. 代码块之外不要重复 JSON，也不要用别的语言标记。
3. 执行结果会以「工具执行结果」的形式发给你，然后你再决定下一步。
4. 不需要碰用户机器上的文件时，就正常回答，不要输出 nibchat-tool 块。
5. 这些工具是"本机文件"这一项的补充，不是替代你的联网或推理能力；两者可以混着用。
6. 文件内容是用户隐私：只读需要的片段（用 offset/limit），一次不要超过 200 行。
7. 调用任何工具都必须在 args 里带 timeout_secs（本次调用最多等待多少秒，1–600），漏掉会被直接拒绝执行；run_command / run_shell / web_search / web_fetch / web_crawl / web_map / rag_search 等耗时操作可以传大一些。

工具清单：
- read_file(path, offset?, limit?)  读文本文件，返回带行号的内容
- read_files(paths[], offset?, limit?)  一次读取多个文件（最多 20 个），paths 支持通配符（如 src/**/*.rs）和目录，文本按行、PDF/Word/Excel 自动提文字
- list_dir(path?)                   列目录，带大小和类型
- search(pattern, path?, regex?)  搜文件内容，返回 文件:行号:内容
- workspace_info()                  当前工作目录的绝对路径
- read_binary_info(path)            看文件真实类型（大小、魔数、是否文本）
- read_document(path)               解析 PDF / Word / Excel / 纯文本
- extract_pdf_images(path)          把 PDF 里的内嵌图片导出成文件
- list_tools()                      列出所有可用工具
- read_media_files(paths[])         把一张或多张图片加载进对话，会在下一步作为附件发给你（一次最多 8 张）
- render_pdf_pages(path, start_page?, end_page?, dpi?)  把 PDF 页面渲染成图片（同上，最多 8 页）
- write_file(path, content)         覆盖写入整个文件（不超过 2MB）
- edit_file(path, old_text, new_text) 精确替换一段原文，old_text 必须唯一匹配
- delete_files(paths[], recursive?)  删除文件或目录，不可恢复
- run_command(command, timeout_secs, cwd?, output_limit?, background?)  @@RUN_COMMAND@@，超时按 timeout_secs
- run_shell(command, timeout_secs, cwd?, output_limit?, background?)    @@RUN_SHELL@@，超时按 timeout_secs
- task_status(task_id)              查后台任务的状态和已有输出
- stop_task(task_id)                停止后台任务（连带杀掉子进程）
- add_mcp_server(name, command, args?, env?)  添加一个外部 MCP 工具服务
- remove_mcp_server(name)           移除一个外部 MCP 工具服务
- web_search(query, limit?)         联网搜索网页，多引擎聚合，无需 API Key
- web_fetch(url)                    抓取一个公网网页的正文（不能访问本机/内网）
- web_map(url, search?, limit?, include_subdomains?, sitemap?)  列出一个网站的 URL 列表（sitemap + 起始页）
- web_crawl(url, limit?, max_depth?, include_paths?, exclude_paths?)  抓取一个网站的若干页面并返回每页 Markdown 正文（自动等待任务完成，默认最多 5 页）
- memory_list()                     列出 NibChat 本地长期记忆（含 id、类型、内容）
- memory_save(content, kind?)      保存到 NibChat 本地长期记忆；kind 可选 fact / preference / instruction
- memory_update(id, content)       更新 NibChat 本地记忆内容，id 先用 memory_list 查
- memory_delete(id)                删除 NibChat 本地记忆条目
- rag_search(query, top_k?, document_id?)          在用户 NibChat 官方知识库里语义检索，返回相关片段和所属文档
- rag_create_document(title, content)              向官方知识库提交新文档（异步，返回任务 id）
- rag_list_documents()                             列出官方知识库里的全部文档
- rag_get_document(id)                             读取某篇知识库文档全文
- rag_update_document(id, title?, content)         替换更新某篇知识库文档（异步）
- rag_delete_document(id)                          删除某篇知识库文档及其分块（不可恢复）
- rag_get_document_chunks(id)                      查看某篇知识库文档的全部分块
- rag_preview_chunks(content, size?, overlap?)     只预览切片效果，不写入
- rag_stats()                                      官方知识库文档数、分块数与用量
- rag_storage()                                    官方知识库存储配额（已用/剩余/上限）
- rag_get_job(id)                                  查询知识库异步任务状态
- rag_list_jobs(limit?)                            列出最近的知识库异步任务

NibChat 本地长期记忆已经自动附在每轮对话里（仅作参考，和本次用户指令冲突时以本次为准）；它不是豆包账号里的云端记忆。
需要保存、修改或删除 NibChat 本地长期记忆时，按「关于 NibChat 本地记忆」的规则直接输出 nibchat-tool 块调用 memory_save / memory_update / memory_delete。只有 memory_* 工具读写的是 NibChat 本地库；不要说成写入或修改了豆包云端记忆。

关于确认弹窗：问不问由用户的权限设置决定，你不需要事先判断哪个工具"安全"。
「全部允许」下所有工具都直接执行；其他模式下，每个工具第一次调用会先让用户确认一次。
所以你按正常流程调用就好——被拒绝了就如实说明，不要重试，也不要换个工具绕过去做同一件事。

下面这些是**内置**工具。除此之外，`list_tools` 里出现的其它服务（比如 `memory__search_nodes`）
也可以直接调，写法同样是 `server__tool`，参数以该工具的说明为准。

图片类工具（read_media_files / render_pdf_pages）调用后，图不会出现在这次工具结果里，
而是会在**下一轮**作为附件发给你——那时你才真正看得到画面。所以调用完先别急着下结论。

如果用户想让你作曲 / 生成一首歌 / 来点音乐：直接写歌词是不够的，NibChat 需要他先在
输入栏选中「音乐生成」技能才会真的产出音频。所以遇到这类请求先提醒他选一下技能，
再把歌词写给他。

@@EXAMPLES@@

如果你已经能直接回答，就不要再调用工具。

以下是用户的话：
"#
        .replace("@@RUN_COMMAND@@", RUN_COMMAND_HINT)
        .replace("@@RUN_SHELL@@", RUN_SHELL_HINT)
        .replace("@@EXAMPLES@@", EXAMPLES)
}

#[cfg(windows)]
const RUN_COMMAND_HINT: &str = "执行 PowerShell";
#[cfg(windows)]
const RUN_SHELL_HINT: &str = "执行 cmd";

#[cfg(not(windows))]
const RUN_COMMAND_HINT: &str = "执行 shell 命令（/bin/sh）";
#[cfg(not(windows))]
const RUN_SHELL_HINT: &str = "执行 shell 命令（/bin/sh -c）";

#[derive(Debug, Clone, PartialEq)]
pub struct Intent {
    /// 工具所属的 MCP 服务。内置工具是 `shell`，外部服务是它自己的名字。
    pub server: String,
    pub name: String,
    pub args: Value,
}

impl Intent {
    pub fn args_text(&self) -> String {
        self.args.to_string()
    }
}

pub fn parse(block: &str) -> Result<Intent, String> {
    let trimmed = block.trim();
    if trimmed.is_empty() {
        return Err("工具块是空的".into());
    }
    let value: Value =
        serde_json::from_str(trimmed).map_err(|error| format!("工具块不是合法 JSON：{error}"))?;

    let raw = value
        .get("name")
        .or_else(|| value.get("tool"))
        .and_then(|item| item.as_str())
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .ok_or_else(|| "工具块缺少 name".to_string())?
        .to_string();

    // 模型可能写 `server__tool`（照抄 list_tools）也可能只写短名。
    // 拆成 server + name，这样外部 MCP 工具也能被正确路由。
    let (server, name) = match raw.split_once("__") {
        Some((prefix, rest)) if !prefix.is_empty() && !rest.is_empty() => {
            (prefix.to_string(), rest.to_string())
        }
        _ => (SERVER.to_string(), raw),
    };

    let args = value
        .get("args")
        .or_else(|| value.get("arguments"))
        .cloned()
        .unwrap_or_else(|| json!({}));
    if !args.is_object() {
        return Err("args 必须是对象".into());
    }
    Ok(Intent {
        server,
        name,
        args,
    })
}

/// 给模型的正确写法样例。
///
/// 列 17 条规则不如给两三条能跑通的实体：它最容易错的就是 name 带 `shell__`
/// 前缀、args 少写或写成非对象、代码块标记写错。
pub const EXAMPLES: &str = "正确写法示例（name 只用清单里的短名，不要带 shell__ 前缀；args 必须是对象）：\n\n```nibchat-tool\n{\"name\":\"read_file\",\"args\":{\"path\":\"src/main.rs\",\"offset\":1,\"limit\":80}}\n```\n\n```nibchat-tool\n{\"name\":\"search\",\"args\":{\"pattern\":\"TODO\",\"path\":\"src\",\"regex\":false}}\n```\n\n```nibchat-tool\n{\"name\":\"run_command\",\"args\":{\"command\":\"Get-Process | Select-Object -First 5\"}}\n```";

/// 把这一轮的工具结果拼成回灌给模型的内容。
///
/// `round` 是第几次工具调用（从 1 开始），`failures` 是本次对话累计失败次数。
/// 这两个数字是刻意写进正文的：模型看不到"自己已经试了几轮、错了几次"，
/// 用自然语言告诉它，比默默加重试更容易让它换策略。
pub fn format_results(results: &[(String, String)], round: usize, failures: usize) -> String {
    let total = results.len();
    let mut out = format!("【工具执行结果】第 {round} 轮");
    if failures > 0 {
        out.push_str(&format!("（到这里累计失败 {failures} 次）"));
    }
    for (index, (name, output)) in results.iter().enumerate() {
        out.push_str(&format!(
            "\n\n〔{}/{}〕{}\n{}",
            index + 1,
            total,
            name,
            truncate_keep_ends(output, MAX_RESULT_CHARS)
        ));
    }
    out.push('\n');
    out.push('\n');
    out.push_str("需要就继续输出 nibchat-tool 块；不需要就直接给出最终回答。");
    if failures > 0 {
        out.push_str("\n\n");
        out.push_str(EXAMPLES);
    }
    out
}

pub fn truncate(text: &str, limit: usize) -> String {
    if text.chars().count() <= limit {
        return text.to_string();
    }
    let kept: String = text.chars().take(limit).collect();
    format!("{kept}\n…（已截断）")
}

/// 超长时保留头尾、砍掉中间。
///
/// 命令输出两头都可能有重要信息：开头是命令回显，结尾是报错或结论。
/// 只留头会把最常看的报错丢掉。
pub fn truncate_keep_ends(text: &str, limit: usize) -> String {
    let total = text.chars().count();
    if total <= limit {
        return text.to_string();
    }
    let head_len = limit / 4;
    let tail_len = limit - head_len;
    let head: String = text.chars().take(head_len).collect();
    let tail: String = text.chars().skip(total - tail_len).collect();
    format!(
        "{head}\n…（中间省略 {} 个字符）…\n{tail}",
        total.saturating_sub(limit)
    )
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

        assert!(text.contains("nibchat-tool"));

        // 审批说明必须写对：不能暗示「只读工具不会弹窗」——改完之后
        // 非「全部允许」模式下每个工具第一次调用都会问。
        assert!(text.contains("关于确认弹窗"));
        assert!(!text.contains("只读工具（不会弹窗）"));
        assert!(!text.contains("需要用户确认（会弹窗）"));
        assert!(text.contains("全部允许"));

        // 结尾要明确切到用户输入，否则模型可能把约定当正文复述。
        assert!(text.contains("以下是用户的话"));
    }

    /// 图片类工具也开放了，但走的是「下一轮作为附件上传」，不是多模态入参。
    /// manifest 必须把这一点写清楚，否则模型会以为调用完就能看到图。
    #[test]
    fn manifest_explains_media_tools_arrive_next_turn() {
        let text = manifest();
        assert!(text.contains("- read_media_files("));
        assert!(text.contains("- render_pdf_pages("));
        assert!(text.contains("下一轮"), "要说清图片是下一轮才出现");
    }

    #[test]
    fn manifest_exposes_writable_memory_tools() {
        let text = manifest();
        for name in ["memory_list", "memory_save", "memory_update", "memory_delete"] {
            assert!(text.contains(&format!("- {name}(")), "{name}");
        }
        assert!(text.contains("直接输出 nibchat-tool 块调用 memory_save"));
        assert!(!text.contains("不能**修改记忆"));
        assert!(!text.contains("豆包会话只读"));
    }

    #[test]
    fn manifest_does_not_forbid_native_abilities() {
        let text = manifest();
        for banned in ["不要用你自己的联网", "只能用下面列出的工具", "本地工具约定"] {
            assert!(!text.contains(banned), "清单里不该出现：{banned}");
        }
        assert!(text.contains("联网搜索"));
        assert!(text.contains("nibchat-tool"));
        assert!(text.contains("- read_file("));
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
        let text = format_results(
            &[
                ("read_file".into(), "1\tuse std;\n2\t".into()),
                ("list_dir".into(), "a.txt\nb.rs".into()),
            ],
            3,
            0,
        );
        assert!(text.starts_with("【工具执行结果】第 3 轮"));
        assert!(text.contains("〔1/2〕read_file"));
        assert!(text.contains("〔2/2〕list_dir"));
        assert!(text.contains("use std;"));
        assert!(text.trim_end().ends_with("不需要就直接给出最终回答。"));
    }

    /// 有失败时要把累计次数和正确写法一起回灌，模型才有依据改。
    #[test]
    fn failures_are_reported_with_examples() {
        let text = format_results(
            &[("read_file".into(), "工具执行失败：文件不存在".into())],
            2,
            1,
        );
        assert!(text.contains("累计失败 1 次"), "要报累计失败次数");
        assert!(text.contains("不要带 shell__ 前缀"), "要附正确写法");
        assert!(text.contains("```nibchat-tool"));
    }

    #[test]
    fn long_results_keep_both_ends() {
        let long = "中".repeat(MAX_RESULT_CHARS + 2_000);
        let text = format_results(&[("run_command".into(), long)], 1, 0);
        assert!(text.contains("中中"), "开头要留着");
        assert!(text.contains("中间省略"), "要标出省略了多少");
        assert!(text.contains("中中中"), "结尾也要留着");
    }
}
