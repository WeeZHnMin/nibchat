pub mod builtin;
pub mod commands;
pub mod files;
pub mod uploads;

pub const BUILTIN_SERVER: &str = "shell";

use rmcp::model::CallToolRequestParams;
use rmcp::service::{RunningService, ServiceExt};
use rmcp::transport::{ConfigureCommandExt, TokioChildProcess};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashMap;
use std::sync::Mutex;
use std::time::Duration;
use tokio::process::Command;
use tokio::sync::Mutex as AsyncMutex;

const CONNECT_TIMEOUT_MS: u64 = 20_000;
const MAX_TOOL_TIMEOUT_SECS: u64 = 600;

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct McpServerConfig {
    pub name: String,
    pub command: String,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub env: HashMap<String, String>,
    #[serde(default = "default_true")]
    pub enabled: bool,
}

fn default_true() -> bool {
    true
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct McpToolInfo {
    pub server: String,
    pub name: String,
    pub description: String,
    pub schema: Value,
    pub input_schema: Value,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct McpServerStatus {
    pub name: String,
    pub command: String,
    pub args: Vec<String>,
    pub env: HashMap<String, String>,
    pub enabled: bool,
    pub connected: bool,
    pub tool_count: usize,
    pub error: Option<String>,
}

type Client = RunningService<rmcp::service::RoleClient, ()>;

pub struct McpManager {
    workspace: Mutex<std::path::PathBuf>,
    configs: Mutex<Vec<McpServerConfig>>,
    // 存 Arc：调用时只在锁内 clone 一份句柄，锁外再 await，避免一个慢 MCP 卡住全部。
    clients: AsyncMutex<HashMap<String, std::sync::Arc<Client>>>,
    tools: AsyncMutex<HashMap<String, Vec<McpToolInfo>>>,
    errors: Mutex<HashMap<String, String>>,
}

pub fn tool_key(server: &str, tool: &str) -> String {
    format!("{server}__{tool}")
}

fn required_timeout_secs(arguments: &Value) -> Option<u64> {
    let raw = arguments
        .get("timeout_secs")
        .or_else(|| arguments.get("timeoutSecs"))?;
    let value = raw
        .as_u64()
        .or_else(|| raw.as_str().and_then(|text| text.trim().parse::<u64>().ok()))?;
    if value == 0 {
        return None;
    }
    Some(value.min(MAX_TOOL_TIMEOUT_SECS))
}

fn strip_timeout_args(mut arguments: Value) -> Value {
    if let Some(object) = arguments.as_object_mut() {
        object.remove("timeout_secs");
        object.remove("timeoutSecs");
    }
    arguments
}

fn with_timeout_param(mut schema: Value, description: String) -> (Value, String) {
    if let Some(object) = schema.as_object_mut() {
        let properties = object
            .entry("properties".to_string())
            .or_insert_with(|| Value::Object(Default::default()));
        if let Some(map) = properties.as_object_mut() {
            map.insert(
                "timeout_secs".into(),
                serde_json::json!({
                    "type": "integer",
                    "minimum": 1,
                    "maximum": MAX_TOOL_TIMEOUT_SECS,
                    "description": "必填：本次调用最多等待多少秒（1–600）。耗时操作可以调大，例如长命令、联网抓取"
                }),
            );
        }
        let required = object
            .entry("required".to_string())
            .or_insert_with(|| Value::Array(Vec::new()));
        if let Some(list) = required.as_array_mut() {
            if !list.iter().any(|item| item.as_str() == Some("timeout_secs")) {
                list.push(Value::String("timeout_secs".into()));
            }
        }
    }
    let description = format!(
        "{description}（每次调用都必须提供 timeout_secs 参数：本次调用超时秒数，1–{MAX_TOOL_TIMEOUT_SECS}，未提供会被拒绝）"
    );
    (schema, description)
}

fn resolve_program(command: &str) -> Result<std::path::PathBuf, String> {
    let trimmed = command.trim();
    if trimmed.is_empty() {
        return Err("启动命令为空".into());
    }
    crate::app::paths::which(trimmed).ok_or_else(|| {
        format!(
            "找不到可执行文件 “{trimmed}”。请确认已安装并在 PATH 中，或填写完整路径{}",
            if cfg!(windows) {
                "（Windows 上 npx/uvx 等通常是 .cmd 文件，如 C:\\Program Files\\nodejs\\npx.cmd）"
            } else {
                ""
            }
        )
    })
}

fn parse_local_tools(source: Value) -> Vec<McpToolInfo> {
    source
        .as_array()
        .map(|items| {
            items
                .iter()
                .filter_map(|tool| {
                    let name = tool.get("name")?.as_str()?.to_string();
                    let raw_schema = tool.get("inputSchema").cloned().unwrap_or(Value::Null);
                    let raw_description = tool
                        .get("description")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string();
                    let (schema, description) = with_timeout_param(raw_schema, raw_description);
                    Some(McpToolInfo {
                        server: BUILTIN_SERVER.into(),
                        name,
                        description,
                        schema: schema.clone(),
                        input_schema: schema,
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

fn server_tools(server: &str, tools: &[rmcp::model::Tool]) -> Vec<McpToolInfo> {
    tools
        .iter()
        .map(|tool| {
            let raw_schema = Value::Object((*tool.input_schema).clone());
            let raw_description = tool
                .description
                .as_ref()
                .map(|text| text.to_string())
                .unwrap_or_default();
            let (schema, description) = with_timeout_param(raw_schema, raw_description);
            McpToolInfo {
                server: server.to_string(),
                name: tool.name.to_string(),
                description,
                schema: schema.clone(),
                input_schema: schema,
            }
        })
        .collect()
}

fn result_text(result: &rmcp::model::CallToolResult) -> String {
    let mut parts = Vec::new();
    for block in &result.content {
        if let rmcp::model::ContentBlock::Text(text) = block {
            parts.push(text.text.clone());
        }
    }
    if parts.is_empty() {
        match result.structured_content.as_ref() {
            Some(value) => value.to_string(),
            None => "（工具没有返回内容）".into(),
        }
    } else {
        parts.join("\n")
    }
}

impl McpManager {
    pub fn new(workspace: std::path::PathBuf) -> Self {
        Self {
            workspace: Mutex::new(workspace),
            configs: Mutex::new(Vec::new()),
            clients: AsyncMutex::new(HashMap::new()),
            tools: AsyncMutex::new(HashMap::new()),
            errors: Mutex::new(HashMap::new()),
        }
    }

    pub fn workspace(&self) -> std::path::PathBuf {
        self.workspace
            .lock()
            .map(|value| value.clone())
            .unwrap_or_else(|_| std::env::temp_dir())
    }

    pub fn set_workspace_path(&self, path: std::path::PathBuf) {
        if let Ok(mut current) = self.workspace.lock() {
            *current = path;
        }
    }

    pub fn set_configs(&self, configs: Vec<McpServerConfig>) {
        if let Ok(mut current) = self.configs.lock() {
            *current = configs;
        }
    }

    pub fn configs(&self) -> Vec<McpServerConfig> {
        self.configs
            .lock()
            .map(|value| value.clone())
            .unwrap_or_default()
    }

    pub fn record_error(&self, server: &str, error: Option<String>) {
        if let Ok(mut errors) = self.errors.lock() {
            match error {
                Some(message) => {
                    errors.insert(server.to_string(), message);
                }
                None => {
                    errors.remove(server);
                }
            }
        }
    }

    pub fn builtin_tools(&self) -> Vec<McpToolInfo> {
        let mut all = parse_local_tools(builtin::tools());
        all.extend(parse_local_tools(files::tools()));
        all.extend(parse_local_tools(crate::tools::web::tools()));
        all.extend(parse_local_tools(crate::feature::memory::tools()));
        all.extend(parse_local_tools(crate::feature::cloud::tools()));
        all
    }

    async fn connect(&self, config: &McpServerConfig) -> Result<Vec<McpToolInfo>, String> {
        let program = resolve_program(&config.command)?;
        let command = Command::new(&program).configure(|cmd| {
            cmd.args(&config.args).envs(&config.env);
            // 后台常驻的子进程不该弹控制台窗口。
            #[cfg(windows)]
            {
                const CREATE_NO_WINDOW: u32 = 0x0800_0000;
                cmd.creation_flags(CREATE_NO_WINDOW);
            }
        });
        let transport = TokioChildProcess::new(command)
            .map_err(|error| format!("无法启动 {}: {error}", config.command))?;
        let client = tokio::time::timeout(
            Duration::from_millis(CONNECT_TIMEOUT_MS),
            ().serve(transport),
        )
        .await
        .map_err(|_| format!("连接超时（{} 秒）", CONNECT_TIMEOUT_MS / 1000))?
        .map_err(|error| format!("握手失败: {error}"))?;
        let listed = client
            .list_tools(Default::default())
            .await
            .map_err(|error| format!("获取工具列表失败: {error}"))?;
        let tools = server_tools(&config.name, &listed.tools);
        self.clients
            .lock()
            .await
            .insert(config.name.clone(), std::sync::Arc::new(client));
        self.tools
            .lock()
            .await
            .insert(config.name.clone(), tools.clone());
        Ok(tools)
    }

    pub async fn refresh(&self) -> Vec<McpToolInfo> {
        // 先取出所有句柄，再逐个关闭。还有调用在跑时 try_unwrap 会失败，
        // 那就直接 drop——RunningService 的 DropGuard 会取消服务。
        let drained: Vec<_> = self.clients.lock().await.drain().map(|(_, c)| c).collect();
        for client in drained {
            if let Ok(service) = std::sync::Arc::try_unwrap(client) {
                let _ = service.cancel().await;
            }
        }
        self.tools.lock().await.clear();
        if let Ok(mut map) = self.errors.lock() { map.clear() }
        let mut all = self.builtin_tools();
        let configs: Vec<McpServerConfig> = self
            .configs()
            .into_iter()
            .filter(|config| config.enabled && config.name != BUILTIN_SERVER)
            .collect();
        for config in configs {
            match self.connect(&config).await {
                Ok(tools) => {
                    self.record_error(&config.name, None);
                    all.extend(tools);
                }
                Err(error) => self.record_error(&config.name, Some(error)),
            }
        }
        all
    }

    pub async fn tools(&self) -> Vec<McpToolInfo> {
        self.collect_tools().await
    }

    async fn collect_tools(&self) -> Vec<McpToolInfo> {
        let configs: Vec<McpServerConfig> = self
            .configs()
            .into_iter()
            .filter(|config| config.enabled)
            .collect();
        for config in configs {
            if config.name == BUILTIN_SERVER {
                continue;
            }
            if self.tools.lock().await.contains_key(&config.name) {
                continue;
            }
            if let Err(error) = self.connect(&config).await {
                self.record_error(&config.name, Some(error));
            }
        }
        let mut all = self.builtin_tools();
        for tools in self.tools.lock().await.values() {
            all.extend(tools.clone());
        }
        all
    }

    #[cfg(test)]
    pub fn is_builtin_tool(&self, tool: &str) -> bool {
        builtin::tool_names().contains(&tool)
            || files::tool_names().contains(&tool)
            || crate::tools::web::tool_names().contains(&tool)
    }

    /// 带取消句柄：流被停止时，跑着的命令能被杀掉。
    pub async fn call_with_media_cancellable(
        &self,
        app: &tauri::AppHandle,
        server: &str,
        tool: &str,
        arguments: Value,
        media: Option<std::sync::Arc<dyn files::MediaSink>>,
        cancel: Option<builtin::CancelFlag>,
    ) -> Result<String, String> {
        let Some(timeout_secs) = required_timeout_secs(&arguments) else {
            return Err(format!(
                "工具 {tool} 缺少必填参数 timeout_secs（本次调用超时秒数，1–{MAX_TOOL_TIMEOUT_SECS}）"
            ));
        };
        let call = async {
            if server == BUILTIN_SERVER {
                return self
                    .call_builtin_with(app, tool, arguments, media, cancel)
                    .await;
            }
            let arguments = strip_timeout_args(arguments);
            // 只在锁内取一份句柄，锁外再 await 调用：慢 MCP 不会堵住其他服务和重连。
            let client = {
                let clients = self.clients.lock().await;
                clients
                    .get(server)
                    .cloned()
                    .ok_or_else(|| format!("MCP 服务 {server} 未连接"))?
            };
            let object = arguments
                .as_object()
                .cloned()
                .unwrap_or_default();
            let result = client
                .call_tool(CallToolRequestParams::new(tool.to_string()).with_arguments(object))
                .await
                .map_err(|error| format!("工具调用失败: {error}"))?;
            if result.is_error.unwrap_or(false) {
                return Err(result_text(&result));
            }
            Ok(result_text(&result))
        };
        match tokio::time::timeout(Duration::from_secs(timeout_secs), call).await {
            Ok(result) => result,
            Err(_) => Err(format!(
                "工具 {tool} 执行超时（超过 {timeout_secs} 秒），已中止"
            )),
        }
    }

    pub async fn call_builtin_with(
        &self,
        app: &tauri::AppHandle,
        tool: &str,
        arguments: Value,
        media: Option<std::sync::Arc<dyn files::MediaSink>>,
        cancel: Option<builtin::CancelFlag>,
    ) -> Result<String, String> {
        if tool == builtin::list_tools_tool() {
            let tools = self.tools().await;
            return Ok(builtin::describe_tools(&tools));
        }
        if tool == builtin::ADD_SERVER_TOOL {
            let name = arguments
                .get("name")
                .and_then(Value::as_str)
                .ok_or("缺少 name 参数")?;
            let command = arguments
                .get("command")
                .and_then(Value::as_str)
                .ok_or("缺少 command 参数")?;
            let args: Vec<String> = arguments
                .get("args")
                .and_then(Value::as_array)
                .map(|items| {
                    items
                        .iter()
                        .filter_map(Value::as_str)
                        .map(str::to_string)
                        .collect()
                })
                .unwrap_or_default();
            let env = arguments
                .get("env")
                .and_then(Value::as_object)
                .map(|map| {
                    map.iter()
                        .filter_map(|(key, value)| {
                            value.as_str().map(|text| (key.clone(), text.to_string()))
                        })
                        .collect()
                })
                .unwrap_or_default();
            return commands::install_server(app, name, command, args, env).await;
        }
        if tool == builtin::REMOVE_SERVER_TOOL {
            let name = arguments
                .get("name")
                .and_then(Value::as_str)
                .ok_or("缺少 name 参数")?;
            return commands::uninstall_server(app, name).await;
        }
        if files::tool_names().contains(&tool) {
            // 这些工具是同步阻塞的（读盘、解析 PDF/Excel），放 spawn_blocking 里跑，
            // 否则会卡住 tokio worker 线程，连累其它会话和事件处理。
            let root = self.workspace();
            let tool = tool.to_string();
            return tokio::task::spawn_blocking(move || {
                files::call_with(&root, &tool, &arguments, media)
            })
            .await
            .map_err(|error| format!("工具执行异常：{error}"))?;
        }
        if crate::tools::web::tool_names().contains(&tool) {
            return crate::tools::web::call(app, tool, &arguments).await;
        }
        if crate::feature::memory::tool_names().contains(&tool) {
            return crate::feature::memory::call(app, tool, &arguments);
        }
        if crate::feature::cloud::tool_names().contains(&tool) {
            return crate::feature::cloud::call(app, tool, &arguments).await;
        }
        builtin::call(tool, &arguments, &self.workspace(), cancel).await
    }

    pub async fn statuses(&self) -> Vec<McpServerStatus> {
        let configs = self.configs();
        let mut result = Vec::new();

        if !configs.iter().any(|config| config.name == BUILTIN_SERVER) {
            result.push(McpServerStatus {
                name: BUILTIN_SERVER.to_string(),
                command: "builtin".into(),
                args: Vec::new(),
                env: HashMap::new(),
                enabled: true,
                connected: true,
                tool_count: self.builtin_tools().len(),
                error: None,
            });
        }
        for config in configs {
            let is_builtin = config.name == BUILTIN_SERVER;
            let (connected, tool_count) = if is_builtin {
                (true, self.builtin_tools().len())
            } else {
                let clients = self.clients.lock().await;
                let connected = clients.contains_key(&config.name);
                drop(clients);
                let count = self
                    .tools
                    .lock()
                    .await
                    .get(&config.name)
                    .map(|tools| tools.len())
                    .unwrap_or(0);
                (connected, count)
            };
            let error = self
                .errors
                .lock()
                .ok()
                .and_then(|map| map.get(&config.name).cloned());
            result.push(McpServerStatus {
                name: config.name,
                command: config.command,
                args: config.args,
                env: config.env,
                enabled: config.enabled,
                connected,
                tool_count,
                error,
            });
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_programs_through_path_and_extensions() {
        #[cfg(windows)]
        {
            let resolved = resolve_program("cmd");
            assert!(resolved.is_ok(), "cmd 应该能在 PATH 中找到");
            let path = resolved.unwrap();
            assert!(path.to_string_lossy().to_lowercase().ends_with(".exe"));
        }
    }

    #[test]
    fn reports_missing_program_clearly() {
        let error = resolve_program("definitely-not-a-real-command-xyz").unwrap_err();
        assert!(error.contains("找不到可执行文件"));
    }

    #[test]
    fn rejects_empty_program() {
        assert!(resolve_program("   ").is_err());
    }

    #[test]
    fn tool_keys_are_namespaced() {
        assert_eq!(tool_key("files", "read"), "files__read");
        assert_eq!(tool_key("shell", "run_command"), "shell__run_command");
    }

    #[test]
    fn builtin_tools_always_available() {
        let manager = McpManager::new(std::env::temp_dir());
        let tools = manager.builtin_tools();
        assert_eq!(
            tools.len(),
            builtin::tool_names().len()
                + files::tool_names().len()
                + crate::tools::web::tool_names().len()
                + crate::feature::memory::tool_names().len()
                + crate::feature::cloud::tool_names().len()
        );
        manager.set_configs(vec![]);
        assert_eq!(manager.builtin_tools().len(), tools.len());
    }

    #[test]
    fn builtin_tools_include_memory_writers() {
        let manager = McpManager::new(std::env::temp_dir());
        let names: Vec<String> = manager
            .builtin_tools()
            .into_iter()
            .map(|tool| tool.name)
            .collect();
        for expected in ["memory_list", "memory_save", "memory_update", "memory_delete"] {
            assert!(names.contains(&expected.to_string()), "{expected}");
        }
    }

    #[test]
    fn builtin_server_reported_even_without_config() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("runtime");
        let manager = McpManager::new(std::env::temp_dir());
        manager.set_configs(vec![]);
        let statuses = runtime.block_on(manager.statuses());
        let builtin = statuses
            .iter()
            .find(|status| status.name == BUILTIN_SERVER)
            .expect("内置服务应出现在状态列表里");
        assert!(builtin.connected);
        assert_eq!(
            builtin.tool_count,
            builtin::tool_names().len()
                + files::tool_names().len()
                + crate::tools::web::tool_names().len()
                + crate::feature::memory::tool_names().len()
                + crate::feature::cloud::tool_names().len()
        );
    }

    #[test]
    fn configured_status_carries_args_and_env() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("runtime");
        let manager = McpManager::new(std::env::temp_dir());
        manager.set_configs(vec![McpServerConfig {
            name: "files".into(),
            command: "npx".into(),
            args: vec![
                "-y".into(),
                "@modelcontextprotocol/server-filesystem".into(),
                "C:\\A B".into(),
            ],
            env: HashMap::from([("TOKEN".into(), "secret".into())]),
            enabled: true,
        }]);
        let statuses = runtime.block_on(manager.statuses());
        let status = statuses
            .iter()
            .find(|status| status.name == "files")
            .expect("配置过的服务应出现在状态列表里");
        assert_eq!(
            status.args,
            vec!["-y", "@modelcontextprotocol/server-filesystem", "C:\\A B"]
        );
        assert_eq!(status.env.get("TOKEN").map(String::as_str), Some("secret"));
        let json = serde_json::to_value(status).expect("serialize");
        assert_eq!(json["args"][2], "C:\\A B");
        assert_eq!(json["env"]["TOKEN"], "secret");
        assert!(json.get("toolCount").is_some());
    }

    #[test]
    fn shell_and_file_tools_both_route_to_builtin() {
        let manager = McpManager::new(std::env::temp_dir());
        assert!(manager.is_builtin_tool("run_command"));
        assert!(manager.is_builtin_tool("read_file"));
        assert!(manager.is_builtin_tool("edit_file"));
        assert!(!manager.is_builtin_tool("some_external_tool"));
    }

    #[test]
    fn flattening_prefers_text_blocks() {
        let result: rmcp::model::CallToolResult =
            serde_json::from_value(serde_json::json!({
                "content": [
                    { "type": "text", "text": "第一行" },
                    { "type": "text", "text": "第二行" }
                ]
            }))
            .expect("parse");
        assert_eq!(result_text(&result), "第一行\n第二行");
    }

    #[test]
    fn flattening_falls_back_to_structured_content() {
        let result: rmcp::model::CallToolResult =
            serde_json::from_value(serde_json::json!({
                "content": [],
                "structuredContent": { "ok": true }
            }))
            .expect("parse");
        assert_eq!(result_text(&result), r#"{"ok":true}"#);
    }

    #[test]
    fn empty_result_is_described() {
        let result: rmcp::model::CallToolResult =
            serde_json::from_value(serde_json::json!({ "content": [] })).expect("parse");
        assert_eq!(result_text(&result), "（工具没有返回内容）");
    }
}
