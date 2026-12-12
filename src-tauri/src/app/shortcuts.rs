use crate::app::window::{main_window, show_main_window};
use std::fs;
use std::path::PathBuf;
use std::sync::Mutex;
use tauri::{AppHandle, Emitter, Manager};
use tauri_plugin_global_shortcut::{GlobalShortcutExt, Shortcut, ShortcutState};

#[derive(Clone, Default, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ShortcutConfig {
    toggle: String,
    new_chat: String,
    history: String,
    translate: String,
    screenshot: String,
}

#[derive(Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ShortcutFailure {
    action: String,
    accelerator: String,
    reason: String,
}

pub struct ShortcutSettings {
    config: Mutex<ShortcutConfig>,
    suspended: Mutex<bool>,
}

impl Default for ShortcutSettings {
    fn default() -> Self {
        Self {
            config: Mutex::new(ShortcutConfig::default()),
            suspended: Mutex::new(false),
        }
    }
}

/// 只在 NibChat 窗口聚焦时生效、不注册为全局热键的动作。
///
/// Ctrl+N / Ctrl+M 这类单修饰键组合在系统层面已被别的程序占用（RegisterHotKey
/// 直接报 1409），而且全局热键是独占的——注册成功就会抢掉其他程序的同名按键。
/// 所以它们只能由前端在窗口内处理。
pub const LOCAL_ACTIONS: [&str; 2] = ["newChat", "history"];

pub fn is_local(action: &str) -> bool {
    LOCAL_ACTIONS.contains(&action)
}

fn shortcuts_path(app: &AppHandle) -> Result<PathBuf, String> {
    crate::app::paths::config_dir(app).map(|path| path.join("shortcuts.json"))
}

fn load_shortcuts(app: &AppHandle) -> ShortcutConfig {
    let Ok(path) = shortcuts_path(app) else {
        return ShortcutConfig::default();
    };
    let Some(config) = crate::app::paths::read_json::<ShortcutConfig>(&path) else {
        return ShortcutConfig::default();
    };

    // 空串是合法的「没绑定」。之前这里直接用 parse::<Shortcut>() 校验，
    // 用户按 ESC 清空后重启就全部判为无效，于是整个配置退回默认值——
    // 看起来就像快捷键被重置了。
    let parsed = [
        parse_optional(&config.toggle),
        parse_optional(&config.new_chat),
        parse_optional(&config.history),
        parse_optional(&config.translate),
        parse_optional(&config.screenshot),
    ];
    if parsed.iter().any(|item| item.is_err()) {
        return ShortcutConfig::default();
    }
    let filled: Vec<&Shortcut> = parsed.iter().flatten().flatten().collect();
    for (index, left) in filled.iter().enumerate() {
        for right in filled.iter().skip(index + 1) {
            if left == right {
                return ShortcutConfig::default();
            }
        }
    }
    config
}

fn save_shortcuts(app: &AppHandle, config: &ShortcutConfig) -> Result<(), String> {
    let path = shortcuts_path(app)?;
    if let Some(directory) = path.parent() {
        fs::create_dir_all(directory).map_err(|error| error.to_string())?;
    }
    let bytes = serde_json::to_vec_pretty(config).map_err(|error| error.to_string())?;
    fs::write(path, bytes).map_err(|error| error.to_string())
}

fn entries(config: &ShortcutConfig) -> [(&'static str, &String); 5] {
    [
        ("toggle", &config.toggle),
        ("newChat", &config.new_chat),
        ("history", &config.history),
        ("translate", &config.translate),
        ("screenshot", &config.screenshot),
    ]
}

/// 当前平台是否支持这个动作。截图只在 Windows 上实现，
/// 其它平台跳过注册，免得用户按下才看到报错。
fn supports(action: &str) -> bool {
    action != "screenshot" || cfg!(windows)
}

fn register_all(
    app: &AppHandle,
    config: &ShortcutConfig,
) -> (Vec<Shortcut>, Vec<ShortcutFailure>) {
    let shortcuts = app.global_shortcut();
    let mut registered = Vec::new();
    let mut failures = Vec::new();
    for (action, accelerator) in entries(config) {
        if is_local(action) || !supports(action) {
            continue;
        }
        // 空串 = 用户按 ESC 清空了这一项，不该当成「注册失败」。
        let Ok(Some(parsed)) = parse_optional(accelerator) else {
            if parse_optional(accelerator).is_err() {
                failures.push(ShortcutFailure {
                    action: action.into(),
                    accelerator: accelerator.clone(),
                    reason: "快捷键格式无法识别".into(),
                });
            }
            continue;
        };
        match shortcuts.register(parsed) {
            Ok(()) => registered.push(parsed),
            Err(error) => failures.push(ShortcutFailure {
                action: action.into(),
                accelerator: accelerator.clone(),
                reason: error.to_string(),
            }),
        }
    }
    (registered, failures)
}

pub fn register(app: &AppHandle) -> Result<(), String> {
    let config = load_shortcuts(app);
    let (_, failures) = register_all(app, &config);
    for failure in &failures {
        eprintln!(
            "NibChat: 快捷键 {} ({}) 注册失败: {}",
            failure.action, failure.accelerator, failure.reason
        );
    }
    let state = app.state::<ShortcutSettings>();
    *state.config.lock().map_err(|error| error.to_string())? = config;
    Ok(())
}

pub fn handle_shortcut(app: &AppHandle, shortcut: &Shortcut, state: ShortcutState) {
    if state != ShortcutState::Pressed {
        return;
    }
    let settings = app.state::<ShortcutSettings>();
    if settings.suspended.lock().map(|value| *value).unwrap_or(false) {
        return;
    }
    // 截图期间按键会一起到达，这里直接按实际请求拦掉，不再依赖标志是否恢复。
    if crate::app::screen_overlay::is_capturing() {
        return;
    }
    let Ok(config) = settings.config.lock() else {
        return;
    };
    let action = if config.toggle.parse::<Shortcut>().ok().as_ref() == Some(shortcut) {
        Some("toggle")
    } else if config.translate.parse::<Shortcut>().ok().as_ref() == Some(shortcut) {
        Some("translate")
    } else if config.screenshot.parse::<Shortcut>().ok().as_ref() == Some(shortcut) {
        Some("screenshot")
    } else {
        None
    };
    drop(config);
    let Some(window) = main_window(app) else {
        return;
    };
    match action {
        Some("toggle") => {
            // 可见就收起；不可见就弹出并切回聊天界面。
            if window.is_visible().unwrap_or(false) {
                let _ = window.hide();
            } else {
                show_main_window(&window);
                let _ = window.emit("shortcut:chat", ());
            }
        }
        // newChat / history 不注册全局热键（见 LOCAL_ACTIONS），由前端在窗口内处理。
        Some("translate") => {
            // 顺手把显示前的可见性广播出去：前端据此判断这次该切过去还是收起。
            let was_visible = window.is_visible().unwrap_or(false);
            show_main_window(&window);
            let _ = window.emit("shortcut:translate", was_visible);
        }
        Some("screenshot") => {
            // 只发起截图，不弹窗：此刻弹出来会挡住要截的内容。截图成功由前端弹窗。
            let _ = window.emit("shortcut:screenshot", ());
        }
        _ => {}
    }
}

#[tauri::command]
pub fn get_shortcuts(state: tauri::State<ShortcutSettings>) -> Result<ShortcutConfig, String> {
    state
        .config
        .lock()
        .map(|config| config.clone())
        .map_err(|error| error.to_string())
}

/// 挂起/恢复全局快捷键：只翻标志，不动系统注册。
///
/// 之前这里会 unregister 再 register，一旦恢复时注册失败（被别的程序抢走、
/// 或覆盖层线程提前结束没走到恢复），全部快捷键就永久失效了。
/// 热键继续保持注册，由 handle_shortcut 读标志决定是否响应。
pub fn suspend(app: &AppHandle, suspended: bool) -> Result<(), String> {
    let state = app.state::<ShortcutSettings>();
    *state.suspended.lock().map_err(|error| error.to_string())? = suspended;
    Ok(())
}

/// 设置页录制快捷键时用：必须真的摘掉系统注册，否则录制中的按键会被热键吃掉。
pub fn set_suspended_for_recording(app: &AppHandle, suspended: bool) -> Result<(), String> {
    suspend(app, suspended)?;
    let state = app.state::<ShortcutSettings>();
    let shortcuts = app.global_shortcut();
    let config = state.config.lock().map_err(|error| error.to_string())?.clone();
    for (action, accelerator) in entries(&config) {
        if is_local(action) || !supports(action) {
            continue;
        }
        let Ok(shortcut) = accelerator.parse::<Shortcut>() else {
            continue;
        };
        if suspended {
            let _ = shortcuts.unregister(shortcut);
        } else {
            let _ = shortcuts.register(shortcut);
        }
    }
    Ok(())
}

#[tauri::command]
pub fn set_shortcuts_suspended(app: AppHandle, suspended: bool) -> Result<(), String> {
    set_suspended_for_recording(&app, suspended)
}

/// 空串表示「不绑定快捷键」——用户在录制时按 ESC 就是这样。
fn parse_optional(text: &str) -> Result<Option<Shortcut>, String> {
    if text.trim().is_empty() {
        return Ok(None);
    }
    text.parse::<Shortcut>()
        .map(Some)
        .map_err(|error| error.to_string())
}

#[tauri::command]
pub fn update_shortcut(
    app: AppHandle,
    toggle: String,
    new_chat: String,
    history: String,
    translate: String,
    screenshot: String,
) -> Result<ShortcutConfig, String> {
    let next = ShortcutConfig {
        toggle,
        new_chat,
        history,
        translate,
        screenshot,
    };
    let next_shortcuts = [
        parse_optional(&next.toggle)?,
        parse_optional(&next.new_chat)?,
        parse_optional(&next.history)?,
        parse_optional(&next.translate)?,
        parse_optional(&next.screenshot)?,
    ];
    // 只有真正绑定了的才参与重复判断；否则三个都清空会被判成「重复」。
    let filled: Vec<&Shortcut> = next_shortcuts.iter().flatten().collect();
    for (index, left) in filled.iter().enumerate() {
        for right in filled.iter().skip(index + 1) {
            if left == right {
                return Err("快捷键不能重复".into());
            }
        }
    }
    let state = app.state::<ShortcutSettings>();
    let mut config = state.config.lock().map_err(|error| error.to_string())?;
    let previous_shortcuts = [
        parse_optional(&config.toggle)?,
        parse_optional(&config.new_chat)?,
        parse_optional(&config.history)?,
        parse_optional(&config.translate)?,
        parse_optional(&config.screenshot)?,
    ];
    let shortcuts = app.global_shortcut();
    let actions = ["toggle", "newChat", "history", "translate", "screenshot"];
    for (action, shortcut) in actions.iter().zip(previous_shortcuts.iter()) {
        if let Some(shortcut) = shortcut {
            if is_local(action) || !supports(action) {
                continue;
            }
            shortcuts
                .unregister(*shortcut)
                .map_err(|error| error.to_string())?;
        }
    }
    let rollback = || {
        for (action, shortcut) in actions.iter().zip(next_shortcuts.iter()) {
            if is_local(action) || !supports(action) {
                continue;
            }
            if let Some(shortcut) = shortcut {
                let _ = shortcuts.unregister(*shortcut);
            }
        }
        for (action, shortcut) in actions.iter().zip(previous_shortcuts.iter()) {
            if is_local(action) || !supports(action) {
                continue;
            }
            if let Some(shortcut) = shortcut {
                let _ = shortcuts.register(*shortcut);
            }
        }
    };
    for (action, shortcut) in actions.iter().zip(next_shortcuts.iter()) {
        if is_local(action) || !supports(action) {
            continue;
        }
        if let Some(shortcut) = shortcut {
            if let Err(error) = shortcuts.register(*shortcut) {
                rollback();
                return Err(error.to_string());
            }
        }
    }
    if let Err(error) = save_shortcuts(&app, &next) {
        rollback();
        return Err(error);
    }
    *config = next.clone();
    Ok(next)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_actions_are_not_registered_globally() {
        // Ctrl+N / Ctrl+M 在系统层面被占用，全局注册必然失败；
        // 这两个动作必须留在窗口内处理。
        assert!(is_local("newChat"));
        assert!(is_local("history"));
        assert!(!is_local("toggle"));
        assert!(!is_local("translate"));
        assert!(!is_local("screenshot"));
    }

    #[test]
    fn empty_string_means_unbound() {
        // 用户按 ESC 清空后存进配置的就是空串，不能当成配置损坏。
        assert!(matches!(parse_optional(""), Ok(None)));
        assert!(matches!(parse_optional("   "), Ok(None)));
        assert!(matches!(parse_optional("\t\n"), Ok(None)));
    }

    #[test]
    fn valid_accelerator_parses_into_some() {
        let parsed = parse_optional("CmdOrControl+Shift+V");
        assert!(parsed.is_ok(), "有效快捷键不该报错");
        assert!(parsed.unwrap().is_some());
    }

    #[test]
    fn garbage_reports_an_error_instead_of_silently_resetting() {
        let parsed = parse_optional("这不是快捷键");
        assert!(parsed.is_err(), "无法解析的内容要明确报错");
    }
}

#[cfg(all(test, windows))]
mod capture_guard_tests {
    use crate::app::screen_overlay;

    #[test]
    fn capturing_is_false_when_nothing_pending() {
        assert!(!screen_overlay::is_capturing());
    }
}
