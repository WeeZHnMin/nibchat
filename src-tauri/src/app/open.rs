use tauri::AppHandle;
use tauri_plugin_opener::OpenerExt;

/// 用系统默认程序打开链接。
///
/// 放在后端而不是前端，是因为插件的 JS 调用失败时错误会被 UI 悄悄吞掉，
/// 用户只看到"点了没反应"。这里插件失败后再直连系统，仍失败就把原因返回给界面。
#[tauri::command]
pub fn open_external(app: AppHandle, url: String) -> Result<(), String> {
    let target = checked_target(&url)?;

    match app.opener().open_url(&target, None::<&str>) {
        Ok(()) => Ok(()),
        Err(error) => fallback(&error.to_string(), &target),
    }
}

#[cfg(windows)]
fn fallback(plugin_error: &str, target: &str) -> Result<(), String> {
    use std::os::windows::process::CommandExt;
    // raw_arg 才能把带 & 的 URL 原样交给 cmd。
    // CREATE_NO_WINDOW：release 下没有控制台，否则会闪一个黑窗。
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let status = std::process::Command::new("cmd")
        .creation_flags(CREATE_NO_WINDOW)
        .raw_arg(format!("/C start \"\" \"{target}\""))
        .status()
        .map_err(|error| format!("打开失败：{plugin_error}；系统调用也失败：{error}"))?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("打开失败：{plugin_error}；（cmd start 返回 {status}）"))
    }
}

#[cfg(target_os = "macos")]
fn fallback(plugin_error: &str, target: &str) -> Result<(), String> {
    let status = std::process::Command::new("open")
        .arg(target)
        .status()
        .map_err(|error| format!("打开失败：{plugin_error}；open 也失败：{error}"))?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("打开失败：{plugin_error}；（open 返回 {status}）"))
    }
}

#[cfg(all(unix, not(target_os = "macos")))]
fn fallback(plugin_error: &str, target: &str) -> Result<(), String> {
    let status = std::process::Command::new("xdg-open")
        .arg(target)
        .status()
        .map_err(|error| format!("打开失败：{plugin_error}；xdg-open 也失败：{error}"))?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("打开失败：{plugin_error}；（xdg-open 返回 {status}）"))
    }
}

fn checked_target(url: &str) -> Result<String, String> {
    let target = url.trim();
    if !(target.starts_with("http://") || target.starts_with("https://")) {
        return Err("只允许打开 http/https 链接".into());
    }
    Ok(target.to_string())
}

#[cfg(test)]
mod tests {
    use super::checked_target;

    #[test]
    fn only_http_links_are_allowed() {
        assert_eq!(
            checked_target("  https://example.com/a?b=1&c=2  ").unwrap(),
            "https://example.com/a?b=1&c=2"
        );
        assert!(checked_target("http://example.com").is_ok());
        assert!(checked_target("file:///C:/Windows").is_err());
        assert!(checked_target("javascript:alert(1)").is_err());
        assert!(checked_target("cmd /c calc").is_err());
    }
}
