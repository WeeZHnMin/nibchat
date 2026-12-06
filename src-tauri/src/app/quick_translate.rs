//! 划词翻译：双击 Ctrl 复制选中的文字，送进翻译页。

use tauri::AppHandle;

#[cfg(windows)]
pub fn install(app: &AppHandle) -> Result<(), String> {
    windows::install(app)
}

#[cfg(not(windows))]
pub fn install(_app: &AppHandle) -> Result<(), String> {
    Err("划词翻译目前只支持 Windows".into())
}

#[cfg(windows)]
mod windows {
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
    use std::sync::{Mutex, OnceLock};
    use std::time::{Duration, Instant};

    use tauri::{AppHandle, Emitter};
    use windows_sys::Win32::Foundation::{LPARAM, LRESULT, WPARAM};
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
        SendInput, INPUT, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP, VK_LCONTROL, VK_RCONTROL,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        CallNextHookEx, DispatchMessageW, GetMessageW, SetWindowsHookExW, TranslateMessage,
        KBDLLHOOKSTRUCT, MSG, WH_KEYBOARD_LL, WM_KEYDOWN, WM_KEYUP, WM_SYSKEYDOWN, WM_SYSKEYUP,
    };

    const DOUBLE_TAP_WINDOW_MS: u64 = 400;
    const CAPTURE_POLL_TIMES: u32 = 30;
    const CAPTURE_POLL_INTERVAL_MS: u64 = 50;

    /// 钩子回调是 `extern "system"`，够不到闭包捕获，状态只能走静态量。
    static APP: OnceLock<AppHandle> = OnceLock::new();
    static LAST_RELEASE: AtomicU64 = AtomicU64::new(0);
    static CTRL_HELD: AtomicBool = AtomicBool::new(false);
    static DIRTY: AtomicBool = AtomicBool::new(false);
    static BUSY: AtomicBool = AtomicBool::new(false);
    static LAST_TEXT: OnceLock<Mutex<String>> = OnceLock::new();

    fn is_repeat(text: &str) -> bool {
        let cache = LAST_TEXT.get_or_init(|| Mutex::new(String::new()));
        let Ok(mut guard) = cache.lock() else {
            return false;
        };
        if guard.as_str() == text {
            return true;
        }
        guard.clear();
        guard.push_str(text);
        false
    }

    fn now_ms() -> u64 {
        static START: OnceLock<Instant> = OnceLock::new();
        START.get_or_init(Instant::now).elapsed().as_millis() as u64
    }

    /// 钩子必须和装载它的线程共存亡，且该线程要有消息循环。
    pub fn install(app: &AppHandle) -> Result<(), String> {
        let _ = APP.set(app.clone());
        std::thread::Builder::new()
            .name("ctrl-double-tap".into())
            .spawn(|| unsafe {
                let hook = SetWindowsHookExW(WH_KEYBOARD_LL, Some(hook_proc), std::ptr::null_mut(), 0);
                if hook.is_null() {
                    eprintln!("[quick-translate] 键盘钩子安装失败，双击 Ctrl 不可用");
                    return;
                }
                let mut msg: MSG = std::mem::zeroed();
                while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
                    TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
            })
            .map_err(|error| format!("无法启动键盘监听线程：{error}"))?;
        Ok(())
    }

    /// 只观察，不拦截：按键照常交给后面的程序。
    unsafe extern "system" fn hook_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
        if code >= 0 {
            let info = &*(lparam as *const KBDLLHOOKSTRUCT);
            let vk = info.vkCode as u16;
            let is_ctrl = vk == VK_LCONTROL || vk == VK_RCONTROL;
            match wparam as u32 {
                WM_KEYDOWN | WM_SYSKEYDOWN => {
                    if is_ctrl {
                        if !CTRL_HELD.swap(true, Ordering::SeqCst) {
                            on_ctrl_press();
                        }
                    } else {
                        DIRTY.store(true, Ordering::SeqCst);
                    }
                }
                WM_KEYUP | WM_SYSKEYUP => {
                    if is_ctrl && CTRL_HELD.swap(false, Ordering::SeqCst) {
                        LAST_RELEASE.store(now_ms(), Ordering::SeqCst);
                    }
                }
                _ => {}
            }
        }
        CallNextHookEx(std::ptr::null_mut(), code, wparam, lparam)
    }

    fn on_ctrl_press() {
        let last = LAST_RELEASE.load(Ordering::SeqCst);
        let dirty = DIRTY.load(Ordering::SeqCst);
        DIRTY.store(false, Ordering::SeqCst);

        if last == 0 {
            return;
        }
        // 间隔太长，或中间夹过 Ctrl+C / Ctrl+V 这类组合键，都不算双击。
        if now_ms().saturating_sub(last) > DOUBLE_TAP_WINDOW_MS || dirty {
            return;
        }

        LAST_RELEASE.store(0, Ordering::SeqCst);
        trigger();
    }

    fn trigger() {
        if BUSY.swap(true, Ordering::SeqCst) {
            return;
        }
        let Some(app) = APP.get().cloned() else {
            BUSY.store(false, Ordering::SeqCst);
            return;
        };
        // 钩子回调里不能阻塞：取字要模拟按键、等剪贴板，单开线程。
        std::thread::spawn(move || {
            let result = capture_selection();
            BUSY.store(false, Ordering::SeqCst);
            match result {
                Ok(text) => {
                    if is_repeat(&text) {
                        return;
                    }
                    crate::app::window::raise_main_window(&app);
                    let _ = app.emit("translate://quick-text", text);
                }
                Err(reason) if reason != "没有选中文字" => {
                    eprintln!("[quick-translate] 取字失败：{reason}");
                }
                Err(_) => {}
            }
        });
    }

    /// 备份剪贴板 → 模拟 Ctrl+C → 等剪贴板更新 → 恢复原内容。
    fn capture_selection() -> Result<String, String> {
        use crate::app::clipboard::{clipboard_sequence, read_clipboard_text};

        let before = read_clipboard_text().ok().unwrap_or_default();
        let backup = Some(before.clone()).filter(|text| !text.is_empty());
        let baseline = clipboard_sequence();

        if let Err(reason) = send_ctrl_c() {
            restore_clipboard(backup);
            return Err(reason);
        }

        let mut captured = None;
        for _ in 0..CAPTURE_POLL_TIMES {
            std::thread::sleep(Duration::from_millis(CAPTURE_POLL_INTERVAL_MS));
            if clipboard_sequence() != baseline {
                let after = read_clipboard_text().ok().unwrap_or_default();
                // 内容必须真的变了且非空，否则多半只是按了两下没选中。
                if !after.trim().is_empty() && after != before {
                    captured = Some(after);
                }
                break;
            }
        }

        restore_clipboard(backup);
        captured.ok_or_else(|| "没有选中文字".to_string())
    }

    fn restore_clipboard(backup: Option<String>) {
        if let Some(text) = backup {
            let _ = crate::app::clipboard::copy_text_to_clipboard(text);
        }
    }

    fn send_ctrl_c() -> Result<(), String> {
        let steps = [
            (VK_LCONTROL, false),
            (b'C' as u16, false),
            (b'C' as u16, true),
            (VK_LCONTROL, true),
        ];
        let mut inputs: [INPUT; 4] = unsafe { std::mem::zeroed() };
        for (index, (vk, up)) in steps.into_iter().enumerate() {
            inputs[index].r#type = INPUT_KEYBOARD;
            inputs[index].Anonymous.ki = KEYBDINPUT {
                wVk: vk,
                wScan: 0,
                dwFlags: if up { KEYEVENTF_KEYUP } else { 0 },
                time: 0,
                dwExtraInfo: 0,
            };
        }
        let sent = unsafe {
            SendInput(
                inputs.len() as u32,
                inputs.as_ptr(),
                std::mem::size_of::<INPUT>() as i32,
            )
        };
        if sent as usize != inputs.len() {
            return Err("模拟复制失败（可能被别的程序拦了）".into());
        }
        Ok(())
    }
}
