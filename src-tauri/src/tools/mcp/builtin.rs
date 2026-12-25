use serde_json::{json, Value};
use std::process::Stdio;
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::Command;

const TIMEOUT_SECS: u64 = 30;
/// 不给 output_limit 时的默认截断长度。
const DEFAULT_OUTPUT_LIMIT: usize = 20_000;

const TOOLS: &str = r#"[
  {
    "name": "run_command",
    "description": "在 Windows 上执行一条 PowerShell 命令并返回输出。适合查询系统信息、列目录、查看进程等操作。删除文件请用 delete_files 工具，不要在这里执行 Remove-Item 或 del；格式化磁盘、修改系统配置等破坏性操作也不要在这里做。",
    "inputSchema": {
      "type": "object",
      "properties": {
        "command": { "type": "string", "description": "要执行的 PowerShell 命令" },
        "cwd": { "type": "string", "description": "工作目录，省略则使用默认目录" },
        "output_limit": { "type": "integer", "minimum": 0, "description": "输出最多保留多少个字符，省略时 20000。传 0 表示不截断、返回全部输出。只有在确实需要读完整结果（比如要逐行分析日志）时才传 0，默认请先用小值，不够再加大。" },
        "background": { "type": "boolean", "description": "true 表示后台运行：立刻返回任务 id 而不等命令结束，之后用 task_status 查进度、stop_task 停掉。长任务（编译、下载、训练）或用户可能中途叫停的任务用它。" }
      },
      "required": ["command"]
    }
  },
  {
    "name": "run_shell",
    "description": "通过 cmd.exe 执行一条命令并返回输出。用于 PowerShell 无法覆盖的场景。删除文件请用 delete_files，不要在这里执行 del 或 rd。",
    "inputSchema": {
      "type": "object",
      "properties": {
        "command": { "type": "string", "description": "要执行的 cmd 命令" },
        "output_limit": { "type": "integer", "minimum": 0, "description": "输出最多保留多少个字符，省略时 20000。传 0 表示不截断、返回全部输出。" }
      },
      "required": ["command"]
    }
  },
  {
    "name": "task_status",
    "description": "查后台任务的运行状态和到目前为止的输出。配合 run_command 的 background 参数使用。任务结束后输出会保留，可以再查一次拿完整结果。",
    "inputSchema": {
      "type": "object",
      "properties": {
        "task_id": { "type": "string", "description": "run_command 返回的任务 id，形如 task-3" }
      },
      "required": ["task_id"]
    }
  },
  {
    "name": "stop_task",
    "description": "停止一个后台任务，连带杀掉它拉起的子进程。用户要求中止正在跑的命令时用它。停止前已有的输出会一并返回。",
    "inputSchema": {
      "type": "object",
      "properties": {
        "task_id": { "type": "string", "description": "要停止的任务 id" }
      },
      "required": ["task_id"]
    }
  },
  {
    "name": "list_tools",
    "description": "列出当前会话中所有可调用的工具（名称、归属服务、说明）。当你不确定有哪些能力可用，或被问到「你能做什么」「有哪些工具」时调用它，不要靠猜测或反复试探。",
    "inputSchema": {
      "type": "object",
      "properties": {},
      "required": []
    }
  },
  {
    "name": "add_mcp_server",
    "description": "为用户添加一个新的外部 MCP 工具服务。当用户说「把某个服务加到 MCP」「帮我装个 XX 工具」时使用。服务会被立即启动并验证：连接失败会自动回滚且不会保存，成功则新工具立即可用。请先用 list_tools 确认名称没有重复。",
    "inputSchema": {
      "type": "object",
      "properties": {
        "name": { "type": "string", "description": "服务的唯一标识，如 filesystem、github" },
        "command": { "type": "string", "description": "启动命令，如 npx、uvx、python、D:\\\\tools\\\\x.exe" },
        "args": { "type": "array", "items": { "type": "string" }, "description": "命令参数，如 [\"-y\", \"@modelcontextprotocol/server-filesystem\", \"D:\\\\work\"]" },
        "env": { "type": "object", "description": "额外的环境变量，通常省略" }
      },
      "required": ["name", "command"]
    }
  },
  {
    "name": "remove_mcp_server",
    "description": "移除一个外部 MCP 工具服务并停止它的进程。当用户说「把 XX 服务删掉 / 停用」「不需要这个工具了」时使用。内置的 shell 服务不能移除。",
    "inputSchema": {
      "type": "object",
      "properties": {
        "name": { "type": "string", "description": "要移除的服务名称，可先用 list_tools 查看" }
      },
      "required": ["name"]
    }
  }
]"#;

pub fn tools() -> Value {
    let mut list: Vec<Value> = serde_json::from_str(TOOLS).unwrap_or_default();
    // 两个 shell 工具的说法和实际执行随平台变，运行时改掉静态文案
    for tool in &mut list {
        match tool.get("name").and_then(Value::as_str) {
            Some("run_command") => {
                tool["description"] = json!(COMMAND_DESC);
                tool["inputSchema"]["properties"]["command"]["description"] = json!(COMMAND_LANG);
            }
            Some("run_shell") => {
                tool["description"] = json!(SHELL_DESC);
                tool["inputSchema"]["properties"]["command"]["description"] = json!(SHELL_LANG);
            }
            _ => {}
        }
    }
    Value::Array(list)
}

#[cfg(windows)]
const COMMAND_DESC: &str =
    "在 Windows 上执行一条 PowerShell 命令并返回输出。适合查询系统信息、列目录、查看进程等操作。删除文件请用 delete_files 工具，不要在这里执行 Remove-Item 或 del；格式化磁盘、修改系统配置等破坏性操作也不要在这里做。";
#[cfg(windows)]
const COMMAND_LANG: &str = "要执行的 PowerShell 命令";
#[cfg(windows)]
const SHELL_DESC: &str =
    "通过 cmd.exe 执行一条命令并返回输出。用于 PowerShell 无法覆盖的场景。删除文件请用 delete_files，不要在这里执行 del 或 rd。";
#[cfg(windows)]
const SHELL_LANG: &str = "要执行的 cmd 命令";

#[cfg(target_os = "macos")]
const COMMAND_DESC: &str =
    "在 macOS 上执行一条 shell 命令并返回输出（通过 /bin/sh -lc，会用登录环境的 PATH）。适合查询系统信息、列目录、查看进程等操作。删除文件请用 delete_files 工具，不要在这里执行 rm；格式化磁盘、修改系统配置等破坏性操作也不要在这里做。";
#[cfg(target_os = "macos")]
const COMMAND_LANG: &str = "要执行的 shell 命令（bash/zsh 语法）";
#[cfg(target_os = "macos")]
const SHELL_DESC: &str =
    "在 macOS 上通过 /bin/sh -c 执行一条命令并返回输出。用于需要原始 shell 语义的场景。删除文件请用 delete_files，不要在这里执行 rm。";
#[cfg(target_os = "macos")]
const SHELL_LANG: &str = "要执行的 shell 命令";

#[cfg(all(unix, not(target_os = "macos")))]
const COMMAND_DESC: &str =
    "在 Linux 上执行一条 shell 命令并返回输出（通过 /bin/sh -lc）。适合查询系统信息、列目录、查看进程等操作。删除文件请用 delete_files 工具，不要在这里执行 rm。";
#[cfg(all(unix, not(target_os = "macos")))]
const COMMAND_LANG: &str = "要执行的 shell 命令";
#[cfg(all(unix, not(target_os = "macos")))]
const SHELL_DESC: &str =
    "在 Linux 上通过 /bin/sh -c 执行一条命令并返回输出。删除文件请用 delete_files，不要在这里执行 rm。";
#[cfg(all(unix, not(target_os = "macos")))]
const SHELL_LANG: &str = "要执行的 shell 命令";

fn strip_clixml(text: &str) -> String {
    if !text.contains("<Objs Version=") {
        return text.to_string();
    }
    let mut kept = Vec::new();
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("#< CLIXML") {
            continue;
        }
        if trimmed.contains("<Objs Version=") {
            continue;
        }
        kept.push(line);
    }
    kept.join("\n")
}

/// 截断正文。limit 为 0 表示不截断。
///
/// 工具说明里明确告诉模型可以传 output_limit: 0 去读全部输出，
/// 这里就不能再有一个隐藏的硬上限。
fn truncate_body(text: String, limit: usize) -> String {
    if limit == 0 {
        return text;
    }
    if text.chars().count() <= limit {
        return text;
    }
    let kept: String = text.chars().take(limit).collect();
    format!("{kept}\n…（输出过长，已截断；需要完整内容请传 output_limit: 0）")
}

/// 命令取消句柄：`cancel` 变为 true 时杀掉整个进程树。
pub type CancelFlag = std::sync::Arc<std::sync::atomic::AtomicBool>;

async fn run(
    program: &str,
    args: &[&str],
    cwd: Option<&str>,
    limit: usize,
    cancel: Option<CancelFlag>,
    timeout_secs: u64,
) -> Result<String, String> {
    let mut command = Command::new(program);
    command
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    if let Some(directory) = cwd.filter(|value| !value.trim().is_empty()) {
        if !std::path::Path::new(directory).is_dir() {
            return Err(format!("工作目录不存在: {directory}"));
        }
        command.current_dir(directory);
    }
    // release 版没有控制台，不设这个标志每跑一条命令都会闪一个黑窗。
    #[cfg(windows)]
    {
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    let mut child = command
        .spawn()
        .map_err(|error| format!("启动失败: {error}"))?;
    let pid = child.id();
    let stdout = child.stdout.take().ok_or("无法读取 stdout")?;
    let stderr = child.stderr.take().ok_or("无法读取 stderr")?;
    let out_sink = std::sync::Arc::new(std::sync::Mutex::new(String::new()));
    let err_sink = std::sync::Arc::new(std::sync::Mutex::new(String::new()));
    let out_task = tokio::spawn(collect_stream(stdout, out_sink.clone()));
    let err_task = tokio::spawn(collect_stream(stderr, err_sink.clone()));

    // 同时等三件事：进程退出、超时、用户点停止。
    let mut cancelled = false;
    let status = {
        let wait = tokio::time::timeout(
            std::time::Duration::from_secs(timeout_secs),
            child.wait(),
        );
        tokio::pin!(wait);
        loop {
            tokio::select! {
                result = &mut wait => {
                    break Some(
                        result
                            .map_err(|_| format!("命令超时（{timeout_secs} 秒）"))?
                            .map_err(|error| format!("等待进程失败: {error}"))?,
                    );
                }
                _ = tokio::time::sleep(std::time::Duration::from_millis(120)) => {
                    if cancel.as_ref().is_some_and(|flag| flag.load(std::sync::atomic::Ordering::SeqCst)) {
                        cancelled = true;
                        break None;
                    }
                }
            }
        }
    };

    if cancelled {
        kill_tree(pid, &mut child);
        out_task.abort();
        err_task.abort();
        return Err("命令已被用户停止".into());
    }

    // 子进程退出不等于管道 EOF：它拉起的后台程序（python、node 之类）
    // 会继承并继续占着 stdout/stderr。这里只等一小段宽限期，
    // 拿不到就断开读取，绝不无限阻塞。
    let stdout = finish_stream(out_task, out_sink).await;
    let stderr = finish_stream(err_task, err_sink).await;

    let status = status.unwrap_or_else(|| unreachable!("非取消分支必得状态"));
    let stderr = strip_clixml(&stderr);
    let code = status.code().unwrap_or(-1);
    let mut output = String::new();
    if !stdout.trim().is_empty() {
        output.push_str(&stdout);
    }
    if !stderr.trim().is_empty() {
        if !output.is_empty() {
            output.push_str("
[stderr]
");
        }
        output.push_str(&stderr);
    }
    if output.trim().is_empty() {
        output = format!("（无输出，退出码 {code}）");
    } else if code != 0 {
        output.push_str(&format!("
[退出码 {code}]"));
    }

    if let Some(directory) = cwd.filter(|value| !value.trim().is_empty()) {
        output.push_str(&format!("
[工作目录] {directory}"));
    }
    Ok(truncate_body(output, limit))
}

/// 边读边追加到共享缓冲，这样超时时也能拿到已经读到的部分。
async fn collect_stream(
    stream: impl tokio::io::AsyncRead + Unpin,
    sink: std::sync::Arc<std::sync::Mutex<String>>,
) {
    let mut lines = BufReader::new(stream).lines();
    while let Ok(Some(line)) = lines.next_line().await {
        if let Ok(mut text) = sink.lock() {
            text.push_str(&line);
            text.push('\n');
        }
    }
}

/// 等读取任务收尾。超时后任务还挂在后台进程的管道上，但已读到的内容
/// 必须留下——前台明明打印过东西却返回空，比截断更难排查。
async fn finish_stream(
    task: tokio::task::JoinHandle<()>,
    sink: std::sync::Arc<std::sync::Mutex<String>>,
) -> String {
    let _ = tokio::time::timeout(std::time::Duration::from_millis(600), task).await;
    sink.lock().map(|text| text.clone()).unwrap_or_default()
}


/// 杀掉整棵进程树。子进程可能又拉起了别的程序，只杀直接子进程不够。
fn kill_tree(pid: Option<u32>, child: &mut tokio::process::Child) {
    // /T 连子孙进程一起杀，/F 强制——只杀直接子进程会留下 python 之类的孙子进程。
    #[cfg(windows)]
    if let Some(pid) = pid {
        let args = ["/PID", &pid.to_string(), "/T", "/F"];
        let _ = std::process::Command::new("taskkill")
            .args(args)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
    #[cfg(not(windows))]
    let _ = pid;
    let _ = child.start_kill();
}

pub fn list_tools_tool() -> &'static str {
    "list_tools"
}

pub const ADD_SERVER_TOOL: &str = "add_mcp_server";
pub const REMOVE_SERVER_TOOL: &str = "remove_mcp_server";

#[cfg(test)]
pub fn tool_names() -> Vec<&'static str> {
    vec![
        "run_command",
        "run_shell",
        "task_status",
        "stop_task",
        list_tools_tool(),
        ADD_SERVER_TOOL,
        REMOVE_SERVER_TOOL,
    ]
}

fn encode_powershell(script: &str) -> String {
    crate::tools::background::encode_powershell(script)
}

pub async fn call(
    tool: &str,
    arguments: &Value,
    workspace: &std::path::Path,
    cancel: Option<CancelFlag>,
) -> Result<String, String> {
    if tool == list_tools_tool() {
        return Ok(String::new());
    }
    if tool == "task_status" {
        let id = arguments
            .get("task_id")
            .and_then(Value::as_str)
            .ok_or("缺少 task_id 参数")?;
        return report_status(id);
    }
    if tool == "stop_task" {
        let id = arguments
            .get("task_id")
            .and_then(Value::as_str)
            .ok_or("缺少 task_id 参数")?;
        return crate::tools::background::stop(id);
    }
    let command = arguments
        .get("command")
        .and_then(Value::as_str)
        .ok_or("缺少 command 参数")?;
    if command.trim().is_empty() {
        return Err("command 不能为空".into());
    }

    let default_cwd = workspace.to_string_lossy().to_string();
    let requested_cwd = arguments
        .get("cwd")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty());
    let cwd = requested_cwd.unwrap_or(&default_cwd);
    let limit = arguments
        .get("output_limit")
        .and_then(Value::as_u64)
        .map(|value| value as usize)
        .unwrap_or(DEFAULT_OUTPUT_LIMIT);
    let timeout_secs = arguments
        .get("timeout_secs")
        .and_then(Value::as_u64)
        .filter(|value| *value > 0)
        .map(|value| value.min(600))
        .unwrap_or(TIMEOUT_SECS);
    // 后台模式：起进程就返回任务 id，之后由模型用 task_status / stop_task 控制。
    if arguments.get("background").and_then(Value::as_bool) == Some(true) {
        let (program, args) = if tool == "run_shell" {
            crate::tools::background::shell_command(command)
        } else {
            let script = format!(
                "$ProgressPreference = 'SilentlyContinue'
                 [Console]::OutputEncoding = [System.Text.Encoding]::UTF8
                 $OutputEncoding = [System.Text.Encoding]::UTF8
                 {command}"
            );
            crate::tools::background::powershell_command(&script)
        };
        let id = crate::tools::background::spawn(&program, &args, Some(cwd))?;
        return Ok(format!(
            "已在后台启动，任务 id：{id}。
用 task_status(\"{id}\") 查进度和输出，用 stop_task(\"{id}\") 中止。"
        ));
    }

    match tool {
        "run_command" => run_command(command, cwd, limit, cancel, timeout_secs).await,
        "run_shell" => run_shell(command, cwd, limit, cancel, timeout_secs).await,
        other => Err(format!("未知工具: {other}")),
    }
}

fn report_status(id: &str) -> Result<String, String> {
    let snapshot = crate::tools::background::status(id)?;
    let mut out = format!(
        "任务 {id}：{}",
        match snapshot.state {
            "running" => "运行中",
            "stopped" => "已停止",
            _ => "已结束",
        }
    );
    if let Some(code) = snapshot.code {
        out.push_str(&format!("（退出码 {code}）"));
    }
    if !snapshot.output.trim().is_empty() {
        out.push_str(&format!("

[输出]
{}", truncate_body(snapshot.output, DEFAULT_OUTPUT_LIMIT)));
    }
    if snapshot.running {
        out.push_str("

还在跑，稍后再查一次就能看到完整输出。");
    } else if !snapshot.running && snapshot.state == "exited" {
        out.push_str("

（任务已自行结束。）");
    }
    Ok(out)
}

#[cfg(windows)]
async fn run_command(command: &str, cwd: &str, limit: usize, cancel: Option<CancelFlag>, timeout_secs: u64) -> Result<String, String> {
    let script = format!(
        "$ProgressPreference = 'SilentlyContinue'\n\
         [Console]::OutputEncoding = [System.Text.Encoding]::UTF8\n\
         $OutputEncoding = [System.Text.Encoding]::UTF8\n\
         {command}"
    );
    let encoded = encode_powershell(&script);
    run(
        "powershell",
        &["-NoProfile", "-NonInteractive", "-EncodedCommand", &encoded],
        Some(cwd),
        limit,
        cancel,
        timeout_secs,
    )
    .await
}

#[cfg(not(windows))]
async fn run_command(command: &str, cwd: &str, limit: usize, cancel: Option<CancelFlag>, timeout_secs: u64) -> Result<String, String> {
    // -l 让 shell 读登录配置，模型才能用上用户 PATH 里的工具
    run("/bin/sh", &["-lc", command], Some(cwd), limit, cancel, timeout_secs).await
}

#[cfg(windows)]
async fn run_shell(command: &str, cwd: &str, limit: usize, cancel: Option<CancelFlag>, timeout_secs: u64) -> Result<String, String> {
    run("cmd", &["/C", command], Some(cwd), limit, cancel, timeout_secs).await
}

#[cfg(not(windows))]
async fn run_shell(command: &str, cwd: &str, limit: usize, cancel: Option<CancelFlag>, timeout_secs: u64) -> Result<String, String> {
    run("/bin/sh", &["-c", command], Some(cwd), limit, cancel, timeout_secs).await
}

pub fn describe_tools(tools: &[crate::tools::mcp::McpToolInfo]) -> String {
    if tools.is_empty() {
        return "当前没有可调用的工具。".into();
    }
    let mut lines = vec![format!("当前共 {} 个可用工具：", tools.len())];
    for tool in tools {
        let description = if tool.description.trim().is_empty() {
            "（无说明）".to_string()
        } else {
            tool.description.replace('\n', " ")
        };
        lines.push(format!(
            "- {}__{} [{}] {}",
            tool.server, tool.name, tool.server, description
        ));
    }
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encoded_command_is_utf16le_base64() {
        use base64::Engine;
        let encoded = encode_powershell("hi");
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(encoded.as_bytes())
            .expect("合法 base64");
        assert_eq!(bytes, vec![b'h', 0, b'i', 0]);
        let decoded = String::from_utf16(
            &bytes
                .chunks_exact(2)
                .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
                .collect::<Vec<_>>(),
        )
        .unwrap();
        assert_eq!(decoded, "hi");
    }

    #[test]
    fn encoded_command_preserves_chinese_and_quotes() {
        use base64::Engine;
        let script = "Write-Output \"中文 $(Get-Location)\"";
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(encode_powershell(script).as_bytes())
            .unwrap();
        let decoded = String::from_utf16(
            &bytes
                .chunks_exact(2)
                .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
                .collect::<Vec<_>>(),
        )
        .unwrap();
        assert_eq!(decoded, script);
    }

    #[test]
    fn clixml_noise_is_stripped() {
        let noisy = "#< CLIXML\n<Objs Version=\"1.1.0.1\" xmlns=\"http://schemas.microsoft.com/powershell/2004/04\"><Obj S=\"progress\"><AV>正在准备首次使用模块。</AV></Obj></Objs>\n真正的内容";
        assert_eq!(strip_clixml(noisy), "真正的内容");
    }

    #[test]
    fn plain_stderr_passes_through() {
        assert_eq!(strip_clixml("error: something failed"), "error: something failed");
    }

    #[test]
    fn exposes_expected_tools() {
        let list = tools();
        let array = list.as_array().expect("array");
        let names: Vec<&str> = array.iter().filter_map(|t| t["name"].as_str()).collect();
        assert_eq!(
            names,
            vec![
                "run_command",
                "run_shell",
                "task_status",
                "stop_task",
                "list_tools",
                "add_mcp_server",
                "remove_mcp_server"
            ]
        );
        assert_eq!(array[0]["inputSchema"]["required"][0], "command");
    }

    #[test]
    fn add_and_remove_tools_require_name() {
        let add = tools()
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["name"] == "add_mcp_server")
            .cloned()
            .unwrap();
        let required: Vec<&str> = add["inputSchema"]["required"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|v| v.as_str())
            .collect();
        assert!(required.contains(&"name"));
        assert!(required.contains(&"command"));
    }

    #[test]
    fn describe_tools_lists_names_and_servers() {
        let tools = vec![
            crate::tools::mcp::McpToolInfo {
                server: "shell".into(),
                name: "run_command".into(),
                description: "执行命令".into(),
                schema: json!({}),
                input_schema: json!({}),
            },
            crate::tools::mcp::McpToolInfo {
                server: "files".into(),
                name: "read_file".into(),
                description: String::new(),
                schema: json!({}),
                input_schema: json!({}),
            },
        ];
        let text = describe_tools(&tools);
        assert!(text.contains("共 2 个"));
        assert!(text.contains("shell__run_command"));
        assert!(text.contains("files__read_file"));
        assert!(text.contains("（无说明）"));
    }

    #[test]
    fn describe_tools_handles_empty() {
        assert_eq!(describe_tools(&[]), "当前没有可调用的工具。");
    }

    fn workspace() -> std::path::PathBuf {
        std::env::temp_dir()
    }

    fn runtime() -> tokio::runtime::Runtime {
        tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .expect("runtime")
    }

    #[test]
    fn rejects_missing_command() {
        let runtime = runtime();
        let result = runtime.block_on(call("run_command", &json!({}), &workspace(), None));
        assert!(result.is_err());
    }

    #[test]
    fn rejects_empty_command() {
        let runtime = runtime();
        let result = runtime.block_on(call("run_shell", &json!({ "command": "  " }), &workspace(), None));
        assert!(result.is_err());
    }

    fn normalize(path: &str) -> String {
        path.trim()
            .trim_start_matches(r"\\?\")
            .replace('/', "\\")
            .trim_end_matches('\\')
            .to_ascii_lowercase()
    }

    #[cfg(windows)]
    #[test]
    fn commands_default_to_the_workspace_root() {
        let runtime = runtime();
        let root = std::env::temp_dir();

        let output = runtime
            .block_on(call(
                "run_command",
                &json!({ "command": "Write-Output \"PWD=$((Get-Location).Path)\"" }),
                &root,
                None,
            ))
            .expect("命令应能执行");
        let line = output
            .lines()
            .find(|line| line.starts_with("PWD="))
            .unwrap_or_else(|| panic!("没有输出 PWD：{output}"));
        let actual = normalize(&line[4..]);
        let expected = normalize(&root.display().to_string());
        assert_eq!(actual, expected, "命令应默认在工作目录执行：{output}");
    }

    #[cfg(windows)]
    #[test]
    fn explicit_cwd_still_wins() {
        let runtime = runtime();
        let elsewhere = std::env::temp_dir();
        let output = runtime
            .block_on(call(
                "run_command",
                &json!({
                    "command": "Write-Output \"PWD=$((Get-Location).Path)\"",
                    "cwd": elsewhere.display().to_string()
                }),
                std::path::Path::new("C:\\"),
                None,
            ))
            .expect("命令应能执行");
        let line = output
            .lines()
            .find(|line| line.starts_with("PWD="))
            .unwrap_or_else(|| panic!("没有输出 PWD：{output}"));
        let actual = normalize(&line[4..]);
        let expected = normalize(&elsewhere.display().to_string());
        assert_eq!(actual, expected, "显式 cwd 应优先：{output}");
    }

    /// 子进程拉起的后台程序会继承并占着 stdout，主进程退出后管道也不会 EOF。
    /// 这里确认命令仍能在合理时间内返回，而不是永久挂住。
    #[cfg(windows)]
    #[test]
    fn background_child_holding_pipe_does_not_hang() {
        let runtime = runtime();
        let started = std::time::Instant::now();
        let output = runtime
            .block_on(call(
                "run_command",
                &json!({
                    "command": "Start-Process -FilePath powershell -ArgumentList '-NoProfile','-Command','Start-Sleep 20' -NoNewWindow; Write-Output 'foreground-done'"
                }),
                &std::env::temp_dir(),
                None,
            ))
            .expect("命令应能返回");
        assert!(
            started.elapsed() < std::time::Duration::from_secs(15),
            "后台进程占着管道时也不该挂住，实际耗时 {:?}",
            started.elapsed()
        );
        assert!(output.contains("foreground-done"), "输出：{output}");
    }

    /// 点停止时应该杀掉整棵进程树，尽快返回。
    #[cfg(windows)]
    #[test]
    fn cancel_stops_a_long_command() {
        let runtime = runtime();
        let flag: CancelFlag = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let trip = flag.clone();
        std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(400));
            trip.store(true, std::sync::atomic::Ordering::SeqCst);
        });

        let started = std::time::Instant::now();
        let result = runtime.block_on(call(
            "run_command",
            &json!({ "command": "Start-Sleep 30" }),
            &std::env::temp_dir(),
            Some(flag),
        ));
        assert!(result.is_err(), "被取消的命令应返回错误");
        assert!(
            started.elapsed() < std::time::Duration::from_secs(10),
            "取消应立即生效，实际耗时 {:?}",
            started.elapsed()
        );
    }

}

#[cfg(all(test, windows))]
mod background_tool_tests {
    use super::*;
    use serde_json::json;

    fn runtime() -> tokio::runtime::Runtime {
        tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .expect("runtime")
    }

    fn workspace() -> std::path::PathBuf {
        std::env::temp_dir()
    }

    fn task_id_of(text: &str) -> String {
        text.split("task-")
            .nth(1)
            .and_then(|rest| {
                let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
                (!digits.is_empty()).then(|| format!("task-{digits}"))
            })
            .unwrap_or_else(|| panic!("回复里没有任务 id：{text}"))
    }

    #[test]
    fn background_mode_returns_before_the_command_finishes() {
        let runtime = runtime();
        let started = std::time::Instant::now();
        let reply = runtime
            .block_on(call(
                "run_command",
                &json!({ "command": "Start-Sleep 20", "background": true }),
                &workspace(),
                None,
            ))
            .expect("后台启动应成功");
        assert!(
            started.elapsed() < std::time::Duration::from_secs(8),
            "不该等命令跑完，实际 {:?}；回复：{reply}",
            started.elapsed()
        );
        let id = task_id_of(&reply);
        runtime.block_on(call("stop_task", &json!({ "task_id": id }), &workspace(), None))
            .expect("应能停止");
    }

    #[test]
    fn status_reports_output_of_a_finished_command() {
        let runtime = runtime();
        let reply = runtime
            .block_on(call(
                "run_command",
                &json!({ "command": "Write-Output 'done-marker'", "background": true }),
                &workspace(),
                None,
            ))
            .expect("后台启动应成功");
        let id = task_id_of(&reply);

        let mut text = String::new();
        for _ in 0..40 {
            std::thread::sleep(std::time::Duration::from_millis(150));
            text = runtime
                .block_on(call("task_status", &json!({ "task_id": id.clone() }), &workspace(), None))
                .expect("能查状态");
            if text.contains("已结束") && text.contains("done-marker") {
                return;
            }
        }
        panic!("等了 6 秒也没看到输出：{text}");
    }

    #[test]
    fn stop_kills_a_long_running_command() {
        let runtime = runtime();
        let reply = runtime
            .block_on(call(
                "run_command",
                &json!({ "command": "Start-Sleep 30", "background": true }),
                &workspace(),
                None,
            ))
            .expect("后台启动应成功");
        let id = task_id_of(&reply);

        std::thread::sleep(std::time::Duration::from_millis(500));
        let running = runtime
            .block_on(call("task_status", &json!({ "task_id": id.clone() }), &workspace(), None))
            .expect("能查状态");
        assert!(running.contains("运行中"), "应报告运行中：{running}");

        let stopped = runtime
            .block_on(call("stop_task", &json!({ "task_id": id.clone() }), &workspace(), None))
            .expect("应能停止");
        assert!(stopped.contains("已停止"), "停止回复不对：{stopped}");

        std::thread::sleep(std::time::Duration::from_millis(600));
        let after = runtime
            .block_on(call("task_status", &json!({ "task_id": id }), &workspace(), None))
            .expect("停止后仍能查");
        assert!(after.contains("已停止"), "停止后状态应是已停止：{after}");
    }

    #[test]
    fn foreground_mode_still_waits_for_the_result() {
        let runtime = runtime();
        let reply = runtime
            .block_on(call(
                "run_command",
                &json!({ "command": "Write-Output 'foreground-ok'" }),
                &workspace(),
                None,
            ))
            .expect("前台执行应成功");
        assert!(reply.contains("foreground-ok"), "前台应直接拿到输出：{reply}");
        assert!(!reply.contains("任务 id"), "前台不该返回任务 id：{reply}");
    }
}
