use tauri::{AppHandle, Manager, WebviewWindow, WindowEvent};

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
    force_foreground(window);
}

/// 显示主窗口并强行提到前台（托盘、任务栏最小化都算）。
pub fn raise_main_window(app: &AppHandle) {
    if let Some(window) = main_window(app) {
        show_main_window(&window);
    }
}

/// Windows 会拒绝后台进程的 `SetForegroundWindow`，从托盘/任务栏唤起的窗口
/// 因此只显示、拿不到焦点。这里先临时置顶再取消，并挂到当前前台线程抢一次。
#[cfg(windows)]
fn force_foreground(window: &WebviewWindow) {
    use windows_sys::Win32::System::Threading::AttachThreadInput;
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::SetActiveWindow;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        BringWindowToTop, GetForegroundWindow, GetWindowThreadProcessId, IsIconic,
        SetForegroundWindow, SetWindowPos, ShowWindow, HWND_NOTOPMOST, HWND_TOPMOST, SW_RESTORE,
        SWP_NOMOVE, SWP_NOSIZE, SWP_SHOWWINDOW,
    };

    let Ok(handle) = window.hwnd() else {
        return;
    };
    let hwnd = handle.0;
    let flags = SWP_NOMOVE | SWP_NOSIZE | SWP_SHOWWINDOW;
    unsafe {
        if IsIconic(hwnd) != 0 {
            ShowWindow(hwnd, SW_RESTORE);
        }

        let foreground = GetForegroundWindow();
        let mut pid = 0u32;
        let target_thread = GetWindowThreadProcessId(hwnd, &mut pid);
        let foreground_thread = GetWindowThreadProcessId(foreground, &mut pid);
        let attached = !foreground.is_null() && target_thread != foreground_thread;
        if attached {
            AttachThreadInput(foreground_thread, target_thread, 1);
        }

        // 先临时置顶再取消，把窗口强行插到 Z 序最前。
        SetWindowPos(hwnd, HWND_TOPMOST, 0, 0, 0, 0, flags);
        BringWindowToTop(hwnd);
        SetActiveWindow(hwnd);
        SetForegroundWindow(hwnd);
        SetWindowPos(hwnd, HWND_NOTOPMOST, 0, 0, 0, 0, flags);

        if attached {
            AttachThreadInput(foreground_thread, target_thread, 0);
        }
    }
}

#[cfg(not(windows))]
fn force_foreground(_window: &WebviewWindow) {}

pub fn toggle_main_window(window: &WebviewWindow) {
    if window.is_visible().unwrap_or(false) {
        let _ = window.hide();
    } else {
        show_main_window(window);
    }
}

#[tauri::command]
pub fn show_window(app: AppHandle) -> Result<(), String> {
    raise_main_window(&app);
    Ok(())
}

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
