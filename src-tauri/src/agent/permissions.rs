use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::sync::Mutex;
use tauri::{AppHandle, Emitter, Manager};

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ApprovalMode {
    #[default]
    Ask,
    Session,
    Always,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PendingApproval {
    pub id: String,
    pub tool: String,
    pub server: String,
    pub arguments: String,
    /// 这条请求在「全部允许」下也必须确认（目前只有疑似敏感信息的记忆写入）。
    pub force_confirm: bool,
    /// 给界面的说明文字；空串表示用工具名生成默认标题。
    pub reason: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PermissionState {
    pub mode: ApprovalMode,
    pub always_allowed: Vec<String>,
}

pub(crate) struct Inner {
    mode: ApprovalMode,
    always_allowed: HashSet<String>,
    session_allowed: HashSet<String>,
    pending: HashMap<String, Pending>,
}

struct Pending {
    stream_id: String,
    tool: String,
    server: String,
    force_confirm: bool,
    sender: tokio::sync::oneshot::Sender<bool>,
}

fn permission_key(server: &str, tool: &str) -> String {
    format!("{server}__{tool}")
}

fn migrate_key(stored: String) -> String {
    if stored.contains("__") {
        stored
    } else {
        permission_key(crate::tools::mcp::BUILTIN_SERVER, &stored)
    }
}

#[derive(Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct StoredPrefs {
    mode: ApprovalMode,
    #[serde(default)]
    always_allowed: Vec<String>,
}

pub struct Permissions {
    inner: Mutex<Inner>,
    path: std::path::PathBuf,
}

impl Permissions {
    pub fn load(app: &AppHandle) -> Self {
        let path = crate::app::paths::config_dir(app)
            .map(|dir| dir.join("permissions.json"))
            .unwrap_or_else(|_| std::path::PathBuf::from("permissions.json"));
        let stored = crate::app::paths::read_json::<StoredPrefs>(&path).unwrap_or_default();
        Self {
            inner: Mutex::new(Inner {
                mode: stored.mode,
                always_allowed: stored
                    .always_allowed
                    .into_iter()
                    .map(migrate_key)
                    .collect(),
                session_allowed: HashSet::new(),
                pending: HashMap::new(),
            }),
            path,
        }
    }

    #[cfg(test)]
    pub fn in_memory() -> Self {
        Self {
            inner: Mutex::new(Inner {
                mode: ApprovalMode::default(),
                always_allowed: HashSet::new(),
                session_allowed: HashSet::new(),
                pending: HashMap::new(),
            }),
            path: std::env::temp_dir().join("nibchat-permissions-test.json"),
        }
    }

    fn save(&self) {
        let prefs = match self.inner.lock() {
            Ok(inner) => StoredPrefs {
                mode: inner.mode,
                always_allowed: inner.always_allowed.iter().cloned().collect(),
            },
            Err(_) => return,
        };
        if let Some(directory) = self.path.parent() {
            let _ = std::fs::create_dir_all(directory);
        }
        if let Ok(bytes) = serde_json::to_vec_pretty(&prefs) {
            let _ = std::fs::write(&self.path, bytes);
        }
    }
}

pub const ALWAYS_CONFIRM_TOOLS: [&str; 0] = [];

fn needs_confirmation_every_time(tool: &str, server: &str) -> bool {
    server == crate::tools::mcp::BUILTIN_SERVER && ALWAYS_CONFIRM_TOOLS.contains(&tool)
}

/// 记忆写入且内容疑似敏感信息（密码、密钥、证件号等）：这次必须问用户，
/// 「全部允许」和「不再询问」都不跳过。
fn memory_sensitive_write(tool: &str, arguments: &str) -> bool {
    if !matches!(tool, "memory_save" | "memory_update") {
        return false;
    }
    crate::feature::memory::looks_sensitive(arguments)
}

/// 审批决策。
///
/// **只有「全部允许」才跳过审批**。`每次询问` / `会话内记住` 下，所有工具都要先问过用户，
/// 包括 `read_file` / `read_document` 这类读取工具——否则它们会绕开审批静默执行，
/// 在路径边界已经放开的前提下等于"模型能静默读整块磁盘"。
pub(crate) fn decide(inner: &Inner, tool: &str, server: &str) -> Decision {
    if inner.mode == ApprovalMode::Always {
        return Decision::Allow;
    }
    if needs_confirmation_every_time(tool, server) {
        return Decision::Ask;
    }
    let key = permission_key(server, tool);
    let allowed = match inner.mode {
        ApprovalMode::Session => inner.session_allowed.contains(&key),
        ApprovalMode::Ask => inner.always_allowed.contains(&key),
        ApprovalMode::Always => true,
    };
    if allowed {
        Decision::Allow
    } else {
        Decision::Ask
    }
}

#[derive(PartialEq, Eq, Debug, Clone, Copy)]
pub enum Decision {
    Allow,
    Ask,
}

impl Permissions {
    pub fn state(&self) -> PermissionState {
        let inner = self.inner.lock().ok();
        let (mode, always) = inner
            .as_ref()
            .map(|guard| (guard.mode, guard.always_allowed.iter().cloned().collect()))
            .unwrap_or((ApprovalMode::Ask, Vec::new()));
        PermissionState {
            mode,
            always_allowed: always,
        }
    }

    pub fn set_mode(&self, mode: ApprovalMode) {
        if let Ok(mut inner) = self.inner.lock() {
            inner.mode = mode;
            if mode != ApprovalMode::Always {
                inner.always_allowed.clear();
            }
            if mode != ApprovalMode::Session {
                inner.session_allowed.clear();
            }
        }
        self.save();
    }

    pub fn allow_always(&self, server: &str, tool: &str) {
        if let Ok(mut inner) = self.inner.lock() {
            inner.always_allowed.insert(permission_key(server, tool));
        }
        self.save();
    }

    fn needs_approval(&self, tool: &str, server: &str) -> bool {
        let Ok(inner) = self.inner.lock() else {
            return true;
        };
        decide(&inner, tool, server) == Decision::Ask
    }

    fn allow_session(&self, server: &str, tool: &str) {
        if let Ok(mut inner) = self.inner.lock() {
            inner.session_allowed.insert(permission_key(server, tool));
        }
    }

    fn remember_in_current_mode(&self, server: &str, tool: &str) {
        let mode = match self.inner.lock() {
            Ok(inner) => inner.mode,
            Err(_) => return,
        };
        match mode {
            ApprovalMode::Ask => self.allow_always(server, tool),
            ApprovalMode::Session => self.allow_session(server, tool),
            ApprovalMode::Always => {}
        }
    }

    fn clear_pending(&self, id: &str) {
        if let Ok(mut inner) = self.inner.lock() {
            inner.pending.remove(id);
        }
    }
}

pub async fn ensure_allowed(
    app: &AppHandle,
    stream_id: &str,
    tool: &str,
    server: &str,
    arguments: &str,
) -> Result<(), String> {
    let state = app.state::<Permissions>();
    let Some((id, receiver)) =
        begin_request(app, &state, stream_id, tool, server, arguments)?
    else {
        return Ok(());
    };
    let active = || {
        app.state::<crate::agent::chat::ActiveStreams>()
            .is_active(stream_id)
    };
    let waited = wait_for_decision(receiver, &active).await;
    finish_request(&state, &id, waited)
}

/// 等待审批的同时盯着流是否已被停止；被停止就立刻放弃，不再傻等 120 秒。
pub async fn ensure_allowed_or_cancelled(
    app: &AppHandle,
    stream_id: &str,
    tool: &str,
    server: &str,
    arguments: &str,
    active: &(dyn Fn() -> bool + Sync),
) -> Result<(), String> {
    let state = app.state::<Permissions>();
    let Some((id, receiver)) =
        begin_request(app, &state, stream_id, tool, server, arguments)?
    else {
        return Ok(());
    };
    let decision = wait_for_decision(receiver, active).await;
    finish_request(&state, &id, decision)
}

/// 三种结局：用户答复、流被停止、等待超时。
#[derive(Debug, PartialEq, Eq)]
enum Wait {
    Answered(bool),
    Cancelled,
    TimedOut,
}

async fn wait_for_decision(
    mut receiver: tokio::sync::oneshot::Receiver<bool>,
    active: &(dyn Fn() -> bool + Sync),
) -> Wait {
    if !active() {
        return Wait::Cancelled;
    }
    let timeout = tokio::time::sleep(std::time::Duration::from_secs(APPROVAL_TIMEOUT_SECS));
    tokio::pin!(timeout);

    loop {
        tokio::select! {
            result = &mut receiver => {
                return match result {
                    Ok(allowed) => Wait::Answered(allowed),
                    Err(_) => Wait::TimedOut,
                };
            }
            _ = &mut timeout => return Wait::TimedOut,
            _ = tokio::time::sleep(CANCEL_POLL_INTERVAL) => {
                if !active() {
                    return Wait::Cancelled;
                }
            }
        }
    }
}

const APPROVAL_TIMEOUT_SECS: u64 = 120;

const CANCEL_POLL_INTERVAL: std::time::Duration = std::time::Duration::from_millis(200);

const CANCELLED_MESSAGE: &str = "已被用户停止，未执行";

/// 需要审批时登记并发出请求；不需要审批返回 None。
fn begin_request(
    app: &AppHandle,
    state: &Permissions,
    stream_id: &str,
    tool: &str,
    server: &str,
    arguments: &str,
) -> Result<Option<(String, tokio::sync::oneshot::Receiver<bool>)>, String> {
    let force_confirm = memory_sensitive_write(tool, arguments);
    if !force_confirm && !state.needs_approval(tool, server) {
        return Ok(None);
    }
    eprintln!("[permission] 等待确认: {server}__{tool}");
    let id = uuid::Uuid::new_v4().to_string();
    let (tx, rx) = tokio::sync::oneshot::channel();
    {
        let mut inner = state.inner.lock().map_err(|error| error.to_string())?;
        inner.pending.insert(
            id.clone(),
            Pending {
                stream_id: stream_id.to_string(),
                tool: tool.to_string(),
                server: server.to_string(),
                force_confirm,
                sender: tx,
            },
        );
    }
    let _ = app.emit(
        "chat://approval-request",
        PendingApproval {
            id: id.clone(),
            tool: tool.to_string(),
            server: server.to_string(),
            arguments: arguments.to_string(),
            force_confirm,
            reason: if force_confirm {
                "写入的记忆内容疑似包含密码、密钥或证件号等敏感信息，确认要保存吗？".into()
            } else {
                String::new()
            },
        },
    );
    Ok(Some((id, rx)))
}

fn finish_request(state: &Permissions, id: &str, decision: Wait) -> Result<(), String> {
    state.clear_pending(id);
    match decision {
        Wait::Answered(true) => Ok(()),
        Wait::Answered(false) => Err("用户拒绝了这次工具调用".into()),
        Wait::Cancelled => Err(CANCELLED_MESSAGE.into()),
        Wait::TimedOut => Err("等待用户确认超时，已取消".into()),
    }
}

#[tauri::command]
pub fn respond_approval(
    app: AppHandle,
    id: String,
    allowed: bool,
    remember: Option<String>,
) -> Result<(), String> {
    let state = app.state::<Permissions>();

    let (tool, server, force_confirm) = {
        let mut inner = state.inner.lock().map_err(|error| error.to_string())?;
        let Some(pending) = inner.pending.remove(&id) else {
            return Err(if inner.pending.is_empty() {
                "没有待确认的请求".to_string()
            } else {
                "请求已过期".to_string()
            });
        };
        let _ = pending.sender.send(allowed);
        (pending.tool, pending.server, pending.force_confirm)
    };
    if allowed
        && !force_confirm
        && !needs_confirmation_every_time(&tool, &server)
        && remember.as_deref() == Some("session")
    {
        state.remember_in_current_mode(&server, &tool);
    }
    Ok(())
}

impl Permissions {
    pub fn begin_turn(&self, stream_id: &str) {
        if let Ok(mut inner) = self.inner.lock() {
            let stale: Vec<String> = inner
                .pending
                .iter()
                .filter(|(_, pending)| pending.stream_id == stream_id)
                .map(|(id, _)| id.clone())
                .collect();
            for id in stale {
                let Some(pending) = inner.pending.remove(&id) else {
                    continue;
                };
                let _ = pending.sender.send(false);
            }
        }
    }
}

#[tauri::command]
pub fn get_permission_state(app: AppHandle) -> Result<PermissionState, String> {
    Ok(app.state::<Permissions>().state())
}

#[tauri::command]
pub fn set_approval_mode(app: AppHandle, mode: ApprovalMode) -> Result<PermissionState, String> {
    let state = app.state::<Permissions>();
    state.set_mode(mode);
    Ok(state.state())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 读取类工具不再免审批：Ask / Session 下它们同样要先问过用户。
    #[test]
    fn read_tools_also_require_approval() {
        let inner = fresh(ApprovalMode::default());
        for tool in [
            "read_file",
            "list_dir",
            "search",
            "read_document",
            "read_media_files",
            "render_pdf_pages",
            "extract_pdf_images",
            "workspace_info",
            "list_tools",
        ] {
            assert_eq!(
                decide(&inner, tool, "shell"),
                Decision::Ask,
                "{tool} 也必须确认"
            );
        }
    }

    /// 只有 Always 才全放行。
    #[test]
    fn only_always_mode_bypasses_everything() {
        let always = fresh(ApprovalMode::Always);
        for tool in ["read_file", "write_file", "run_command", "delete_files"] {
            assert_eq!(decide(&always, tool, "shell"), Decision::Allow, "{tool}");
        }

        let ask = fresh(ApprovalMode::Ask);
        for tool in ["read_file", "write_file", "run_command"] {
            assert_eq!(decide(&ask, tool, "shell"), Decision::Ask, "{tool}");
        }
    }

    #[test]
    fn always_mode_allows_everything() {
        let permissions = Permissions::in_memory();
        assert!(permissions.needs_approval("write_file", "shell"));
        permissions.set_mode(ApprovalMode::Always);
        assert!(!permissions.needs_approval("write_file", "shell"));
        assert!(!permissions.needs_approval("run_command", "shell"));
    }

    #[test]
    fn session_mode_remembers_approved_tools() {
        let permissions = Permissions::in_memory();
        permissions.set_mode(ApprovalMode::Session);
        assert!(permissions.needs_approval("run_command", "shell"));
        permissions.allow_session("shell", "run_command");
        assert!(!permissions.needs_approval("run_command", "shell"));
        assert!(permissions.needs_approval("write_file", "shell"));
    }

    #[test]
    fn ask_mode_honors_always_allowed_list() {
        let permissions = Permissions::in_memory();
        assert!(permissions.needs_approval("write_file", "shell"));
        permissions.allow_always("shell", "write_file");
        assert!(!permissions.needs_approval("write_file", "shell"));
        assert!(permissions.needs_approval("run_command", "shell"));
    }

    #[test]
    fn approvals_do_not_leak_across_servers() {
        let permissions = Permissions::in_memory();
        permissions.allow_always("shell", "write_file");
        assert!(!permissions.needs_approval("write_file", "shell"));

        assert!(permissions.needs_approval("write_file", "filesystem"));
    }

    #[test]
    fn legacy_bare_keys_gain_a_server_prefix() {
        assert_eq!(migrate_key("write_file".into()), "shell__write_file");

        assert_eq!(
            migrate_key("filesystem__read_text_file".into()),
            "filesystem__read_text_file"
        );
    }

    #[test]
    fn remember_button_works_in_every_mode() {
        for mode in [ApprovalMode::Ask, ApprovalMode::Session] {
            let permissions = Permissions::in_memory();
            permissions.set_mode(mode);
            assert!(permissions.needs_approval("write_file", "shell"));
            permissions.remember_in_current_mode("shell", "write_file");
            assert!(
                !permissions.needs_approval("write_file", "shell"),
                "{mode:?} 模式下记住后不应再问"
            );
        }
    }

    fn fresh(mode: ApprovalMode) -> Inner {
        Inner {
            mode,
            always_allowed: HashSet::new(),
            session_allowed: HashSet::new(),
            pending: HashMap::new(),
        }
    }

    #[test]
    fn sensitive_memory_writes_force_confirmation() {
        assert!(memory_sensitive_write(
            "memory_save",
            r#"{"content":"用户的密码是 123456"}"#
        ));
        assert!(memory_sensitive_write(
            "memory_update",
            r#"{"id":"a","content":"API key sk-abcdef1234567890"}"#
        ));
        assert!(!memory_sensitive_write(
            "memory_save",
            r#"{"content":"用户偏好简洁回答，先给结论"}"#
        ));
        assert!(!memory_sensitive_write(
            "memory_list",
            r#"{"content":"密码"}"#
        ));
    }

    #[test]
    fn prefs_survive_serialization() {
        let prefs = StoredPrefs {
            mode: ApprovalMode::Always,
            always_allowed: vec!["write_file".into()],
        };
        let bytes = serde_json::to_vec(&prefs).unwrap();
        let restored: StoredPrefs = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(restored.mode, ApprovalMode::Always);
        assert_eq!(restored.always_allowed, vec!["write_file".to_string()]);
    }

    #[test]
    fn missing_or_corrupt_prefs_fall_back_to_ask() {
        let default = StoredPrefs::default();
        assert_eq!(default.mode, ApprovalMode::Ask);
        assert!(default.always_allowed.is_empty());
        assert!(serde_json::from_slice::<StoredPrefs>(b"not json").is_err());
    }

    #[test]
    fn session_allow_is_per_tool() {
        let permissions = Permissions::in_memory();
        permissions.set_mode(ApprovalMode::Session);
        permissions.allow_session("shell", "write_file");
        assert!(!permissions.needs_approval("write_file", "shell"));
        assert!(permissions.needs_approval("run_command", "shell"));
    }

    #[test]
    fn default_state_requires_approval_for_mutating_tools() {
        let inner = fresh(ApprovalMode::default());
        for tool in [
            "write_file",
            "edit_file",
            "run_command",
            "run_shell",
            "add_mcp_server",
            "remove_mcp_server",
        ] {
            assert_eq!(decide(&inner, tool, "shell"), Decision::Ask, "{tool} 必须确认");
        }
    }

    #[test]
    fn external_write_tools_require_approval() {
        let inner = fresh(ApprovalMode::default());
        assert_eq!(decide(&inner, "create_entities", "memory"), Decision::Ask);
        assert_eq!(decide(&inner, "search_nodes", "memory"), Decision::Ask);
        assert_eq!(decide(&inner, "read_text_file", "filesystem"), Decision::Ask);
        assert_eq!(decide(&inner, "write_file", "filesystem"), Decision::Ask);
    }

    #[test]
    fn external_tools_need_explicit_allow() {
        let mut inner = fresh(ApprovalMode::default());
        inner
            .always_allowed
            .insert(permission_key("filesystem", "write_text_file"));
        assert_eq!(decide(&inner, "write_text_file", "filesystem"), Decision::Allow);
        assert_eq!(decide(&inner, "write_file", "filesystem"), Decision::Ask);
    }

    #[test]
    fn ask_and_session_modes_deny_until_explicitly_allowed() {
        for mode in [ApprovalMode::Ask, ApprovalMode::Session] {
            let inner = fresh(mode);
            assert_eq!(decide(&inner, "run_command", "shell"), Decision::Ask, "{mode:?}");
        }
    }

    #[test]
    fn never_asks_in_always_mode() {
        let inner = fresh(ApprovalMode::Always);
        for tool in ["write_file", "run_command", "add_mcp_server"] {
            assert_eq!(decide(&inner, tool, "shell"), Decision::Allow);
        }
    }

    #[test]
    fn delete_is_never_treated_as_read_only() {
        let inner = fresh(ApprovalMode::Ask);
        assert_eq!(decide(&inner, "delete_files", "shell"), Decision::Ask);
    }

    #[test]
    fn delete_can_be_remembered_per_mode() {
        let permissions = Permissions::in_memory();
        permissions.set_mode(ApprovalMode::Ask);
        assert!(permissions.needs_approval("delete_files", "shell"));

        permissions.remember_in_current_mode("shell", "delete_files");
        assert!(!permissions.needs_approval("delete_files", "shell"));

        assert!(permissions.needs_approval("write_file", "shell"));
    }

    #[test]
    fn always_confirm_set_is_empty_but_mechanism_intact() {
        assert!(ALWAYS_CONFIRM_TOOLS.is_empty());
        assert!(!needs_confirmation_every_time("delete_files", "shell"));
    }

    #[test]
    fn delete_requires_approval() {
        let inner = fresh(ApprovalMode::default());
        assert_eq!(decide(&inner, "delete_files", "shell"), Decision::Ask);
    }

    #[test]
    fn switching_mode_clears_other_scope() {
        let permissions = Permissions::in_memory();
        permissions.set_mode(ApprovalMode::Session);
        permissions.allow_session("shell", "run_command");
        permissions.set_mode(ApprovalMode::Ask);
        assert!(permissions.needs_approval("run_command", "shell"));
    }

    fn wait_on(active: &(dyn Fn() -> bool + Sync)) -> Wait {
        let (_tx, rx) = tokio::sync::oneshot::channel();
        tauri::async_runtime::block_on(wait_for_decision(rx, active))
    }

    #[test]
    fn cancelled_stream_ends_the_approval_wait_immediately() {
        let started = std::time::Instant::now();
        let wait = wait_on(&|| false);
        assert_eq!(wait, Wait::Cancelled);
        assert!(
            started.elapsed() < std::time::Duration::from_secs(2),
            "停止之后不该继续等满 120 秒"
        );
    }

    #[test]
    fn user_answer_ends_the_wait() {
        let (tx, rx) = tokio::sync::oneshot::channel();
        tx.send(true).unwrap();
        let wait = tauri::async_runtime::block_on(wait_for_decision(rx, &|| true));
        assert_eq!(wait, Wait::Answered(true));
    }

    #[test]
    fn dropped_sender_counts_as_timeout_not_approval() {
        let (tx, rx) = tokio::sync::oneshot::channel::<bool>();
        drop(tx);
        let wait = tauri::async_runtime::block_on(wait_for_decision(rx, &|| true));
        assert_eq!(wait, Wait::TimedOut);
    }

    #[test]
    fn cancellation_is_reported_to_the_caller_as_its_own_error() {
        let state = Permissions::in_memory();
        let cancelled = finish_request(&state, "no-such-id", Wait::Cancelled);
        assert_eq!(cancelled.unwrap_err(), CANCELLED_MESSAGE);

        let denied = finish_request(&state, "no-such-id", Wait::Answered(false));
        assert_eq!(denied.unwrap_err(), "用户拒绝了这次工具调用");

        assert!(finish_request(&state, "no-such-id", Wait::Answered(true)).is_ok());
    }

    fn add_pending(
        permissions: &Permissions,
        id: &str,
        stream_id: &str,
    ) -> tokio::sync::oneshot::Receiver<bool> {
        let (sender, receiver) = tokio::sync::oneshot::channel();
        permissions.inner.lock().unwrap().pending.insert(
            id.to_string(),
            Pending {
                stream_id: stream_id.to_string(),
                tool: "write_file".into(),
                server: "shell".into(),
                force_confirm: false,
                sender,
            },
        );
        receiver
    }

    #[test]
    fn pending_requests_coexist_and_finish_by_id() {
        let state = Permissions::in_memory();
        let mut first = add_pending(&state, "first", "stream-a");
        let mut second = add_pending(&state, "second", "stream-b");
        assert_eq!(state.inner.lock().unwrap().pending.len(), 2);

        assert!(finish_request(&state, "first", Wait::Cancelled).is_err());

        let inner = state.inner.lock().unwrap();
        assert_eq!(inner.pending.len(), 1);
        assert!(inner.pending.contains_key("second"));
        drop(inner);
        assert!(matches!(
            first.try_recv(),
            Err(tokio::sync::oneshot::error::TryRecvError::Closed)
        ));
        assert!(matches!(
            second.try_recv(),
            Err(tokio::sync::oneshot::error::TryRecvError::Empty)
        ));
    }

    #[test]
    fn begin_turn_only_cancels_pending_for_its_stream() {
        let state = Permissions::in_memory();
        let mut first = add_pending(&state, "p1", "stream-a");
        let mut second = add_pending(&state, "p2", "stream-b");
        let _third = add_pending(&state, "p3", "stream-a");

        state.begin_turn("stream-a");

        assert!(matches!(first.try_recv(), Ok(false)));
        assert!(matches!(
            second.try_recv(),
            Err(tokio::sync::oneshot::error::TryRecvError::Empty)
        ));
        let inner = state.inner.lock().unwrap();
        assert_eq!(inner.pending.len(), 1);
        assert!(inner.pending.contains_key("p2"));
    }
}
