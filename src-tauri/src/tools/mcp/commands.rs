use crate::tools::mcp::{McpManager, McpServerConfig, McpServerStatus};
use std::fs;
use std::path::PathBuf;
use tauri::{AppHandle, Manager};

fn config_path(app: &AppHandle) -> Result<PathBuf, String> {
    crate::app::paths::config_dir(app).map(|path| path.join("mcp.json"))
}

fn save(app: &AppHandle, configs: &[McpServerConfig]) -> Result<(), String> {
    let path = config_path(app)?;
    if let Some(directory) = path.parent() {
        fs::create_dir_all(directory).map_err(|error| error.to_string())?;
    }
    let bytes = serde_json::to_vec_pretty(configs).map_err(|error| error.to_string())?;
    fs::write(path, bytes).map_err(|error| error.to_string())
}

fn load(app: &AppHandle) -> Vec<McpServerConfig> {
    config_path(app)
        .ok()
        .and_then(|path| fs::read(path).ok())
        .and_then(|bytes| serde_json::from_slice::<Vec<McpServerConfig>>(&bytes).ok())
        .map(|configs| {
            configs
                .into_iter()
                .filter(|config| config.name != crate::tools::mcp::BUILTIN_SERVER)
                .collect()
        })
        .unwrap_or_default()
}

pub fn initialize(app: &AppHandle) {
    let manager = app.state::<McpManager>();
    manager.set_configs(load(app));
}

#[tauri::command]
pub fn get_workspace(app: AppHandle) -> Result<String, String> {
    Ok(app.state::<McpManager>().workspace().display().to_string())
}

#[tauri::command]
pub fn reveal_workspace(app: AppHandle) -> Result<(), String> {
    let root = app.state::<McpManager>().workspace();
    reveal_path(&root)
}

#[tauri::command]
pub fn reveal_in_workspace(app: AppHandle, path: String) -> Result<(), String> {
    let root = app.state::<McpManager>().workspace();
    let target = crate::app::paths::resolve(&root, &path)?;
    if !target.exists() {
        return Err(format!("文件不存在：{path}"));
    }
    reveal_path(&target)
}

/// 在系统资源管理器中打开并选中目标；文件或目录都适用。
fn reveal_path(target: &std::path::Path) -> Result<(), String> {
    if target.is_dir() {
        return tauri_plugin_opener::open_path(target, None::<&str>)
            .map_err(|error| format!("无法打开目录：{error}"));
    }
    tauri_plugin_opener::reveal_item_in_dir(target)
        .map_err(|error| format!("无法在资源管理器中定位：{error}"))
}

/// 前端在回复里发现一个文件引用时，到工作目录里找它：
/// 先按原样（相对/绝对）解析；找不到再按文件名（去掉路径前缀后）
/// 遍历工作目录匹配，这样 `/mnt/data/报告.pdf` 或 `uploads/报告.pdf`
/// 这种带前缀写法也能对上工作目录里的 `报告.pdf`。
/// 返回匹配到的绝对路径，找不到返回 None。
#[tauri::command]
pub fn probe_workspace_file(app: AppHandle, text: String) -> Option<String> {
    let root = app.state::<McpManager>().workspace();
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Ok(candidate) = crate::app::paths::resolve(&root, trimmed) {
        if candidate.is_file() {
            return Some(candidate.display().to_string());
        }
    }
    let basename = trimmed
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(trimmed)
        .to_lowercase();
    if basename.is_empty() {
        return None;
    }
    for file in collect_workspace_files(&root, 0, &mut 0) {
        let name = file
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("")
            .to_lowercase();
        if name == basename {
            return Some(file.display().to_string());
        }
    }
    None
}

const SKIP_DIRS: [&str; 8] = [
    ".git",
    "node_modules",
    "target",
    "dist",
    "build",
    ".venv",
    "__pycache__",
    ".nibchat",
];

fn collect_workspace_files(
    dir: &std::path::Path,
    depth: usize,
    count: &mut usize,
) -> Vec<PathBuf> {
    if depth > 8 || *count > 20000 {
        return Vec::new();
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut files = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().to_string();
        if path.is_dir() {
            if SKIP_DIRS.contains(&name.as_str()) || name.starts_with('.') {
                continue;
            }
            files.extend(collect_workspace_files(&path, depth + 1, count));
        } else {
            *count += 1;
            files.push(path);
        }
    }
    files
}

#[tauri::command]
pub fn open_workspace_file(app: AppHandle, path: String) -> Result<(), String> {
    use tauri_plugin_opener::OpenerExt;
    let root = app.state::<McpManager>().workspace();
    let target = crate::app::paths::resolve(&root, &path)?;
    if !target.is_file() {
        return Err(format!("文件不存在：{path}"));
    }
    app.opener()
        .open_path(target.to_string_lossy(), None::<&str>)
        .map_err(|error| format!("无法打开文件：{error}"))
}

#[tauri::command]
pub fn save_attachment(app: AppHandle, name: String, data: String) -> Result<String, String> {
    use base64::Engine;
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(data.as_bytes())
        .map_err(|error| format!("附件数据无效：{error}"))?;
    let root = app.state::<McpManager>().workspace();
    let path = crate::tools::mcp::uploads::save(&root, &name, &bytes)?;

    crate::tools::mcp::uploads::prune(&root, 50);
    Ok(path)
}

#[tauri::command]
pub fn import_folder(app: AppHandle, path: String) -> Result<crate::tools::mcp::uploads::FolderSaved, String> {
    let root = app.state::<McpManager>().workspace();
    crate::tools::mcp::uploads::import_folder(&root, std::path::Path::new(&path))
}

#[tauri::command]
pub fn save_folder(
    app: AppHandle,
    name: String,
    files: Vec<crate::tools::mcp::uploads::FolderFile>,
) -> Result<crate::tools::mcp::uploads::FolderSaved, String> {
    use base64::Engine;
    if files.is_empty() {
        return Err("文件夹里没有文件".into());
    }
    let decoded: Vec<(String, Vec<u8>)> = files
        .into_iter()
        .map(|file| {
            let bytes = base64::engine::general_purpose::STANDARD
                .decode(file.data.as_bytes())
                .map_err(|error| format!("{} 数据无效：{error}", file.path))?;
            Ok((file.path, bytes))
        })
        .collect::<Result<_, String>>()?;
    let root = app.state::<McpManager>().workspace();
    crate::tools::mcp::uploads::save_folder(&root, &name, &decoded)
}

#[tauri::command]
pub fn get_workspace_history(app: AppHandle) -> Result<Vec<String>, String> {
    Ok(crate::app::paths::workspace_history(&app))
}

#[tauri::command]
pub fn forget_workspace(
    app: AppHandle,
    path: String,
    delete_files: Option<bool>,
) -> Result<Vec<String>, String> {
    crate::app::paths::remove_workspace(&app, &path, delete_files.unwrap_or(false))
}

#[tauri::command]
pub fn set_workspace(app: AppHandle, path: String) -> Result<String, String> {
    let resolved = crate::app::paths::set_workspace(&app, &path)?;
    app.state::<McpManager>().set_workspace_path(resolved.clone());
    Ok(resolved.display().to_string())
}

#[tauri::command]
pub async fn get_mcp_servers(app: AppHandle) -> Result<Vec<McpServerStatus>, String> {
    Ok(app.state::<McpManager>().statuses().await)
}

#[tauri::command]
pub async fn save_mcp_servers(
    app: AppHandle,
    servers: Vec<McpServerConfig>,
) -> Result<Vec<McpServerStatus>, String> {
    for server in &servers {
        if server.name.trim().is_empty() {
            return Err("服务名称不能为空".into());
        }
        if server.command.trim().is_empty() {
            return Err(format!("{} 缺少启动命令", server.name));
        }
    }
    let mut names = std::collections::HashSet::new();
    for server in &servers {
        if !names.insert(server.name.trim().to_string()) {
            return Err(format!("服务名称重复：{}", server.name));
        }
    }
    save(&app, &servers)?;
    let manager = app.state::<McpManager>();
    manager.set_configs(servers);
    manager.refresh().await;
    Ok(manager.statuses().await)
}

#[tauri::command]
pub async fn refresh_mcp(app: AppHandle) -> Result<Vec<McpServerStatus>, String> {
    let manager = app.state::<McpManager>();
    manager.refresh().await;
    Ok(manager.statuses().await)
}

pub async fn install_server(
    app: &AppHandle,
    name: &str,
    command: &str,
    args: Vec<String>,
    env: std::collections::HashMap<String, String>,
) -> Result<String, String> {
    let trimmed_name = name.trim();
    if trimmed_name.is_empty() {
        return Err("服务名称不能为空".into());
    }
    if trimmed_name == crate::tools::mcp::BUILTIN_SERVER {
        return Err("shell 是保留名称，请换一个".into());
    }
    if command.trim().is_empty() {
        return Err("启动命令不能为空".into());
    }
    let mut configs = load(app);
    if configs.iter().any(|item| item.name == trimmed_name) {
        return Err(format!("已存在名为 {trimmed_name} 的服务，请直接使用或先移除"));
    }
    let previous = configs.clone();
    configs.push(McpServerConfig {
        name: trimmed_name.to_string(),
        command: command.trim().to_string(),
        args,
        env,
        enabled: true,
    });

    let manager = app.state::<McpManager>();
    manager.set_configs(configs.clone());
    let tools = manager.refresh().await;
    let status = manager.statuses().await;
    let entry = status
        .iter()
        .find(|item| item.name == trimmed_name)
        .ok_or("保存后未找到该服务")?;

    if let Some(error) = &entry.error {
        manager.set_configs(previous.clone());
        let _ = save(app, &previous);
        manager.refresh().await;
        return Err(format!("连接失败，已回滚：{error}"));
    }
    save(app, &configs)?;
    let names: Vec<String> = tools
        .iter()
        .filter(|tool| tool.server == trimmed_name)
        .map(|tool| tool.name.clone())
        .collect();
    if names.is_empty() {
        return Ok(format!(
            "已添加服务 {trimmed_name}，但它没有声明任何工具"
        ));
    }
    Ok(format!(
        "已添加服务 {trimmed_name}，可用工具 {} 个：{}",
        names.len(),
        names.join("、")
    ))
}

pub async fn uninstall_server(app: &AppHandle, name: &str) -> Result<String, String> {
    let trimmed = name.trim();
    if trimmed == crate::tools::mcp::BUILTIN_SERVER {
        return Err("shell 是内置服务，不能移除".into());
    }
    let mut configs = load(app);
    let before = configs.len();
    configs.retain(|item| item.name != trimmed);
    if configs.len() == before {
        return Err(format!("没有找到名为 {trimmed} 的服务"));
    }
    let manager = app.state::<McpManager>();
    manager.set_configs(configs.clone());
    manager.refresh().await;
    save(app, &configs)?;
    Ok(format!("已移除服务 {trimmed}，它的工具不再可用"))
}
