use std::os::windows::process::CommandExt;
use std::process::Command;

use tauri::AppHandle;
use tauri_plugin_opener::OpenerExt;

/// 用系统默认程序打开链接。
///
/// 放在后端而不是前端，是因为插件的 JS 调用失败时错误会被 UI 悄悄吞掉，
/// 用户只看到"点了没反应"。这里两条路都试，失败时把原因返回给界面。
#[tauri::command]
pub fn open_external(app: AppHandle, url: String) -> Result<(), String> {
    let target = checked_target(&url)?;

    match app.opener().open_url(&target, None::<&str>) {
        Ok(()) => Ok(()),
        Err(error) => {
            // 插件内部走的是 shell open，某些环境下会失败；直接交给系统更稳
            let status = Command::new("cmd")
                .raw_arg(format!("/C start \"\" \"{target}\""))
                .status()
                .map_err(|fallback| format!("打开失败：{error}；系统调用也失败：{fallback}"))?;
            if status.success() {
                Ok(())
            } else {
                Err(format!("打开失败：{error}；（cmd start 返回 {status}）"))
            }
        }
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
