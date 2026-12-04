use tauri::{AppHandle, Manager, WebviewUrl, WebviewWindow, WebviewWindowBuilder, WindowEvent};

pub const TRANSLATE_LABEL: &str = "translate";

pub fn main_window(app: &AppHandle) -> Option<WebviewWindow> {
    app.get_webview_window("main")
}

pub fn install_close_to_tray(window: &WebviewWindow) {
    let handle = window.clone();
    window.on_window_event(move |event| {
        if let WindowEvent::CloseRequested { api, .. } = event {
            api.prevent_close();
            let _ = handle.hide();
        }
    });
}

pub fn show_main_window(window: &WebviewWindow) {
    let _ = window.show();
    let _ = window.unminimize();
    let _ = window.set_focus();
}

pub fn toggle_main_window(window: &WebviewWindow) {
    if window.is_visible().unwrap_or(false) {
        let _ = window.hide();
    } else {
        show_main_window(window);
    }
}

/// 把窗口收进系统托盘（关闭按钮和 ESC 都走这条路）。
#[tauri::command]
pub fn hide_to_tray(window: tauri::Window) -> Result<(), String> {
    window.hide().map_err(|error| error.to_string())
}

#[tauri::command]
pub fn minimize_window(window: tauri::Window) -> Result<(), String> {
    window.minimize().map_err(|error| error.to_string())
}

#[tauri::command]
pub fn toggle_always_on_top(window: tauri::Window) -> Result<bool, String> {
    let is_pinned = !window
        .is_always_on_top()
        .map_err(|error| error.to_string())?;
    window
        .set_always_on_top(is_pinned)
        .map_err(|error| error.to_string())?;
    Ok(is_pinned)
}

/// 打开翻译窗口。
///
/// 只在第一次付 WebView2 的启动成本；之后都是「显示已有窗口」，毫秒级。
/// 关窗走隐藏而不是销毁，所以反复开关不会重来一遍。
#[tauri::command]
pub async fn open_translate_window(app: AppHandle) -> Result<(), String> {
    if let Some(window) = app.get_webview_window(TRANSLATE_LABEL) {
        let _ = window.unminimize();
        let _ = window.show();
        let _ = window.set_focus();
        return Ok(());
    }

    let window = WebviewWindowBuilder::new(
        &app,
        TRANSLATE_LABEL,
        WebviewUrl::App("translate.html".into()),
    )
    .title("翻译 · NibChat")
    .inner_size(540.0, 666.0)
    .min_inner_size(420.0, 480.0)
    .decorations(false)
    .transparent(true)
    .shadow(false)
    .center()
    .additional_browser_args("--remote-debugging-port=9334")
    .build()
    .map_err(|error| error.to_string())?;

    // 关闭 = 藏起来，下次打开才快。
    let handle = window.clone();
    window.on_window_event(move |event| {
        if let WindowEvent::CloseRequested { api, .. } = event {
            api.prevent_close();
            let _ = handle.hide();
        }
    });
    Ok(())
}