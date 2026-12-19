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
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Mutex, OnceLock};
    use std::time::{Duration, Instant};

    use tauri::{AppHandle, Emitter};
    use windows_sys::Win32::Foundation::{LPARAM, LRESULT, WPARAM};
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
        SendInput, INPUT, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP, VK_LCONTROL, VK_RCONTROL,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        CallNextHookEx, DispatchMessageW, GetMessageW, SetWindowsHookExW, TranslateMessage,
        UnhookWindowsHookEx, KBDLLHOOKSTRUCT, MSG, WH_KEYBOARD_LL, WM_KEYDOWN, WM_KEYUP,
        WM_SYSKEYDOWN, WM_SYSKEYUP,
    };

    const DOUBLE_TAP_WINDOW_MS: u64 = 150;
    /// 自己模拟按键的标记。钩子是全局的，会把我们发出去的 Ctrl+C 也收进来，
    /// 不排除就会污染双击判断的状态。
    const SYNTHETIC: usize = 0x4E49_4243;
    const CAPTURE_POLL_TIMES: u32 = 30;
    const CAPTURE_POLL_INTERVAL_MS: u64 = 50;

    /// 钩子回调是 `extern "system"`，够不到闭包捕获，状态只能走静态量。
    static APP: OnceLock<AppHandle> = OnceLock::new();
    /// 钩子句柄。系统在回调超时等情况会静默卸载它，失效后要重装。
    static HOOK: OnceLock<Mutex<isize>> = OnceLock::new();
    static CTRL_HELD: AtomicBool = AtomicBool::new(false);
    static BUSY: AtomicBool = AtomicBool::new(false);
    static TAP: OnceLock<Mutex<DoubleTap>> = OnceLock::new();

    #[derive(Default)]
    pub(super) struct DoubleTap {
        last_release: Option<u64>,
        hold_dirty: bool,
        candidate: bool,
    }

    impl DoubleTap {
        pub(super) fn press(&mut self, now: u64) {
            let last = self.last_release.take();
            self.hold_dirty = false;
            self.candidate =
                last.is_some_and(|at| now.saturating_sub(at) <= DOUBLE_TAP_WINDOW_MS);
        }

        pub(super) fn release(&mut self, now: u64) -> bool {
            let dirty = std::mem::take(&mut self.hold_dirty);
            let candidate = std::mem::take(&mut self.candidate);
            if dirty {
                self.last_release = None;
                return false;
            }
            if candidate {
                return true;
            }
            self.last_release = Some(now);
            false
        }

        pub(super) fn other_key(&mut self, ctrl_held: bool) {
            if ctrl_held {
                self.hold_dirty = true;
            } else {
                self.last_release = None;
            }
        }
    }

    fn with_tap<R>(f: impl FnOnce(&mut DoubleTap) -> R) -> R {
        let mut guard = match TAP.get_or_init(|| Mutex::new(DoubleTap::default())).lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        f(&mut guard)
    }

    fn now_ms() -> u64 {
        static START: OnceLock<Instant> = OnceLock::new();
        START.get_or_init(Instant::now).elapsed().as_millis() as u64
    }

    fn hook_slot() -> &'static Mutex<isize> {
        HOOK.get_or_init(|| Mutex::new(0))
    }

    fn store_hook(value: isize) {
        if let Ok(mut guard) = hook_slot().lock() {
            *guard = value;
        }
    }

    fn load_hook() -> isize {
        hook_slot().lock().map(|guard| *guard).unwrap_or(0)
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
                store_hook(hook as isize);

                // 低级键盘钩子只属于安装它的线程，且必须由该线程的消息循环派发。
                // 从别的线程重装会让回调失去派发者，双击 Ctrl 直接失效。
                let mut msg: MSG = std::mem::zeroed();
                while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
                    TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
                UnhookWindowsHookEx(load_hook() as _);
            })
            .map_err(|error| format!("无法启动键盘监听线程：{error}"))?;
        Ok(())
    }


    /// 只观察，不拦截：按键照常交给后面的程序。
    unsafe extern "system" fn hook_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
        if code >= 0 {
            let info = &*(lparam as *const KBDLLHOOKSTRUCT);
            if info.dwExtraInfo == SYNTHETIC {
                return CallNextHookEx(std::ptr::null_mut(), code, wparam, lparam);
            }
            let vk = info.vkCode as u16;
            let is_ctrl = vk == VK_LCONTROL || vk == VK_RCONTROL;
            match wparam as u32 {
                WM_KEYDOWN | WM_SYSKEYDOWN => {
                    if is_ctrl {
                        if !CTRL_HELD.swap(true, Ordering::SeqCst) {
                            with_tap(|tap| tap.press(now_ms()));
                        }
                    } else {
                        let held = CTRL_HELD.load(Ordering::SeqCst);
                        with_tap(|tap| tap.other_key(held));
                    }
                }
                WM_KEYUP | WM_SYSKEYUP => {
                    if is_ctrl && CTRL_HELD.swap(false, Ordering::SeqCst)
                        && with_tap(|tap| tap.release(now_ms()))
                    {
                        trigger();
                    }
                }
                _ => {}
            }
        }
        CallNextHookEx(std::ptr::null_mut(), code, wparam, lparam)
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
                // 只看有没有拿到非空文本。选中的内容恰好等于剪贴板旧值也算选中，
                // 那种情况交给前端判断要不要重新翻译。
                let after = read_clipboard_text().ok().unwrap_or_default();
                if !after.trim().is_empty() {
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
                dwExtraInfo: SYNTHETIC,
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

#[cfg(test)]
mod tests {
    use super::windows::DoubleTap;

    fn tap(dt: &mut DoubleTap, press: u64, release: u64) -> bool {
        dt.press(press);
        dt.release(release)
    }

    #[test]
    fn double_tap_within_window_triggers() {
        let mut dt = DoubleTap::default();
        assert!(!tap(&mut dt, 0, 50));
        assert!(tap(&mut dt, 100, 150));
    }

    #[test]
    fn gap_counts_from_ctrl_release() {
        let mut dt = DoubleTap::default();
        assert!(!tap(&mut dt, 0, 50));
        assert!(tap(&mut dt, 200, 250));
    }

    #[test]
    fn too_slow_is_not_double_tap() {
        let mut dt = DoubleTap::default();
        assert!(!tap(&mut dt, 0, 50));
        assert!(!tap(&mut dt, 201, 250));
    }

    #[test]
    fn combo_ctrl_is_not_a_first_tap() {
        let mut dt = DoubleTap::default();
        dt.press(0);
        dt.other_key(true);
        assert!(!dt.release(60));
        assert!(!tap(&mut dt, 100, 150));
    }

    #[test]
    fn ctrl_c_then_ctrl_v_does_not_trigger() {
        let mut dt = DoubleTap::default();
        dt.press(0);
        dt.other_key(true);
        dt.release(50);
        dt.press(80);
        dt.other_key(true);
        assert!(!dt.release(130));
        assert!(!tap(&mut dt, 160, 200));
    }

    #[test]
    fn key_between_taps_breaks_the_pair() {
        let mut dt = DoubleTap::default();
        assert!(!tap(&mut dt, 0, 50));
        dt.other_key(false);
        assert!(!tap(&mut dt, 100, 150));
    }

    #[test]
    fn combo_then_double_tap_still_works() {
        let mut dt = DoubleTap::default();
        dt.press(0);
        dt.other_key(true);
        dt.release(50);
        assert!(!tap(&mut dt, 200, 250));
        assert!(tap(&mut dt, 300, 350));
    }

    #[test]
    fn triple_tap_triggers_once() {
        let mut dt = DoubleTap::default();
        assert!(!tap(&mut dt, 0, 50));
        assert!(tap(&mut dt, 100, 150));
        assert!(!tap(&mut dt, 200, 250));
        assert!(tap(&mut dt, 300, 350));
    }
}
