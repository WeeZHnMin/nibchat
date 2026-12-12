//! 截图覆盖层。
//!
//! 常驻一个隐藏的全屏 Win32 窗口，不依赖 UI 框架、也不改动主窗口：
//! 截图时先抓屏、把成品画进窗口，然后才显示——用户看到的第一帧
//! 就已经是加了遮罩的截图，没有窗口放大或变黑的中间态。

use std::path::PathBuf;
use tauri::AppHandle;
#[cfg(windows)]
use tauri::Manager;

#[cfg(windows)]
static OVERLAY_HWND: std::sync::atomic::AtomicIsize = std::sync::atomic::AtomicIsize::new(0);

#[cfg(windows)]
pub(crate) const WM_APP_BEGIN: u32 = 0x8000 + 1;
#[cfg(windows)]
pub(crate) const WM_APP_CANCEL: u32 = 0x8000 + 2;

/// 一次待处理的截图请求。
#[cfg(windows)]
struct Pending {
    purpose: String,
    exclude_main: bool,
    started: std::time::Instant,
}

/// 超过这个时长的请求一律视为残留。
///
/// 覆盖层线程异常结束、或命令中途 panic 时 PENDING 不会被清掉，
/// 不清就会让 is_capturing 永远为真，所有快捷键跟着失效。
#[cfg(windows)]
const STALE_AFTER: std::time::Duration = std::time::Duration::from_secs(600);

#[cfg(windows)]
static PENDING: std::sync::Mutex<Option<Pending>> = std::sync::Mutex::new(None);

/// 主窗口是否正被排除在截屏之外。
#[cfg(windows)]
static EXCLUDED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

#[derive(Clone, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "camelCase", default)]
pub struct CaptureConfig {
    pub exclude_main: bool,
    /// 当前平台是否支持截图。前端据此隐藏入口，而不是让人点了报错。
    pub supported: bool,
}

impl Default for CaptureConfig {
    fn default() -> Self {
        Self {
            exclude_main: true,
            supported: cfg!(windows),
        }
    }
}

/// 写盘只落 exclude_main，supported 是运行期算出来的。
#[derive(serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "camelCase", default)]
struct StoredCaptureConfig {
    exclude_main: bool,
}

impl Default for StoredCaptureConfig {
    fn default() -> Self {
        Self { exclude_main: true }
    }
}

fn config_path(app: &AppHandle) -> Result<PathBuf, String> {
    crate::app::paths::config_dir(app).map(|dir| dir.join("capture.json"))
}

fn load(app: &AppHandle) -> CaptureConfig {
    let stored = config_path(app)
        .ok()
        .and_then(|path| crate::app::paths::read_json::<StoredCaptureConfig>(&path))
        .unwrap_or_default();
    CaptureConfig {
        exclude_main: stored.exclude_main,
        supported: cfg!(windows),
    }
}

#[tauri::command]
pub fn get_capture_config(app: AppHandle) -> CaptureConfig {
    load(&app)
}

#[tauri::command]
pub fn set_capture_config(app: AppHandle, config: CaptureConfig) -> Result<(), String> {
    let path = config_path(&app)?;
    if let Some(directory) = path.parent() {
        std::fs::create_dir_all(directory).map_err(|error| error.to_string())?;
    }
    let stored = StoredCaptureConfig {
        exclude_main: config.exclude_main,
    };
    let bytes = serde_json::to_vec_pretty(&stored).map_err(|error| error.to_string())?;
    std::fs::write(path, bytes).map_err(|error| error.to_string())
}

/// 启动截图线程并等窗口建好。之后每次截图只付抓屏和画一帧的成本。
pub fn install(app: &AppHandle) -> Result<(), String> {
    #[cfg(windows)]
    {
        use std::time::Duration;
        let (tx, rx) = std::sync::mpsc::channel::<Result<(), String>>();
        let app = app.clone();
        std::thread::Builder::new()
            .name("screenshot-overlay".into())
            .spawn(move || windows::run(app, tx))
            .map_err(|error| error.to_string())?;
        rx.recv_timeout(Duration::from_secs(10))
            .map_err(|_| "截图窗口初始化超时".to_string())?
    }
    #[cfg(not(windows))]
    {
        let _ = app;
        Err("屏幕截图目前只支持 Windows".into())
    }
}

/// 发起一次截图。purpose 由前端生成，原样带回，用来区分多个调用方。
///
/// excludeMain 指定抓屏时是否把主窗口排除出画面：快捷键那条路传 false
/// （NibChat 本来就在后台），输入框里的截图按钮按菜单里的勾选走。
///
/// 必须写成 async：同步命令跑在主线程上，run_on_main_thread 排的队就永远轮不到。
#[tauri::command]
pub async fn begin_screen_capture(
    app: AppHandle,
    purpose: String,
    exclude_main: Option<bool>,
) -> Result<(), String> {
    #[cfg(windows)]
    {
        use std::sync::atomic::Ordering;
        let handle = OVERLAY_HWND.load(Ordering::SeqCst);
        if handle == 0 {
            return Err("截图模块未就绪".into());
        }
        let exclude_main = exclude_main.unwrap_or_else(|| load(&app).exclude_main);
        {
            let mut guard = PENDING.lock().map_err(|error| error.to_string())?;
            if guard.is_some() {
                return Err("正在截图".into());
            }
            *guard = Some(Pending {
                purpose,
                exclude_main,
                started: std::time::Instant::now(),
            });
        }
        if exclude_main {
            exclude_main_window(&app).await;
        }
        // 覆盖层显示期间挂起全局快捷键：否则再按一次截图会并发进入，
        // 留下一个永远等不到结果的监听，之后截图快捷键就整个失效了。
        let _ = crate::app::shortcuts::suspend(&app, true);
        if windows::notify(handle) {
            return Ok(());
        }
        let _ = crate::app::shortcuts::suspend(&app, false);
        if let Ok(mut guard) = PENDING.lock() {
            guard.take();
        }
        restore_main_window(&app);
        Err("无法唤起截图窗口".into())
    }
    #[cfg(not(windows))]
    {
        let _ = (app, purpose, exclude_main);
        Err("屏幕截图目前只支持 Windows".into())
    }
}

/// 读回截图字节并删掉临时文件。
///
/// 不走 asset 协议：打包后 CSP 会拦 `fetch(asset://…)`，而开发时没有这道 CSP，
/// 于是只有发行版拿不到图。IPC 本身不受 CSP 约束，直接用字节传。
#[tauri::command]
pub fn take_screenshot(path: String) -> Result<Vec<u8>, String> {
    let bytes = std::fs::read(&path).map_err(|error| error.to_string())?;
    let _ = std::fs::remove_file(&path);
    Ok(bytes)
}

/// 把主窗口从截屏里排除。
///
/// 不能改成隐藏再显示：transparent 窗口的 WebView2 这时会丢掉不透明背景，
/// 整个窗口变成半透明。系统的排除接口不动窗口状态，只是不让它进截屏。
#[cfg(windows)]
async fn exclude_main_window(app: &AppHandle) -> bool {
    use std::sync::atomic::Ordering;
    let Some(window) = app.get_webview_window("main") else {
        return false;
    };
    if !window.is_visible().unwrap_or(true) {
        return false;
    }
    let Ok(handle) = window.hwnd() else {
        return false;
    };
    let hwnd = handle.0 as isize;

    let (tx, rx) = tokio::sync::oneshot::channel();
    let _ = app.run_on_main_thread(move || {
        let applied = unsafe {
            windows_sys::Win32::UI::WindowsAndMessaging::SetWindowDisplayAffinity(
                hwnd as *mut std::ffi::c_void,
                windows_sys::Win32::UI::WindowsAndMessaging::WDA_EXCLUDEFROMCAPTURE,
            )
        };
        let _ = tx.send(applied != 0);
    });

    let Ok(applied) = rx.await else {
        return false;
    };
    if applied {
        EXCLUDED.store(true, Ordering::SeqCst);
    }
    applied
}

#[cfg(windows)]
fn restore_main_window(app: &AppHandle) {
    use std::sync::atomic::Ordering;
    if !EXCLUDED.swap(false, Ordering::SeqCst) {
        return;
    }
    let Some(window) = app.get_webview_window("main") else {
        return;
    };
    let handle = window.clone();
    let _ = app.run_on_main_thread(move || {
        if let Ok(hwnd) = handle.hwnd() {
            unsafe {
                windows_sys::Win32::UI::WindowsAndMessaging::SetWindowDisplayAffinity(
                    hwnd.0 as *mut std::ffi::c_void,
                    windows_sys::Win32::UI::WindowsAndMessaging::WDA_NONE,
                );
            }
        }
        let _ = handle.set_focus();
    });
}

/// 是否有截图正在进行。热键回调用它拦截穿透，比单看挂起标志可靠：
/// 覆盖层异常退出时标志可能没来得及恢复，这里以实际请求为准。
pub fn is_capturing() -> bool {
    #[cfg(windows)]
    {
        let Ok(mut guard) = PENDING.lock() else {
            return false;
        };
        let Some(pending) = guard.as_ref() else {
            return false;
        };
        if pending.started.elapsed() > STALE_AFTER {
            *guard = None;
            return false;
        }
        true
    }
    #[cfg(not(windows))]
    {
        false
    }
}

#[cfg(windows)]
fn take_pending() -> Option<Pending> {
    PENDING.lock().ok().and_then(|mut guard| guard.take())
}

#[cfg(windows)]
#[derive(serde::Serialize, Clone)]
#[serde(rename_all = "camelCase")]
struct ShotResult {
    purpose: String,
    path: String,
    width: u32,
    height: u32,
}

#[cfg(windows)]
#[derive(serde::Serialize, Clone)]
#[serde(rename_all = "camelCase")]
struct ShotCancel {
    purpose: String,
}

#[cfg(windows)]
mod windows {
    use super::{take_pending, ShotCancel, ShotResult};
    use std::sync::atomic::Ordering;
    use std::sync::mpsc::Sender;
    use std::time::{SystemTime, UNIX_EPOCH};
    use tauri::{AppHandle, Emitter};
    use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
    use windows_sys::Win32::Graphics::Gdi::{
        BeginPaint, BitBlt, CreateCompatibleDC, CreateDIBSection, CreatePen, CreateSolidBrush,
        DeleteDC, DeleteObject, DrawTextW, EndPaint, FillRect, GetDC, GetStockObject,
        InvalidateRect, Rectangle, ReleaseDC, SelectObject, SetBkMode, SetTextColor, UpdateWindow,
        BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS, DT_CALCRECT, DT_CENTER, DT_LEFT,
        DT_NOPREFIX, DT_SINGLELINE, DT_VCENTER, HBITMAP, HDC, HGDIOBJ, NULL_BRUSH, PAINTSTRUCT, PS_SOLID,
        SRCCOPY, TRANSPARENT,
    };
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows_sys::Win32::UI::HiDpi::{
        SetThreadDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
    };
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
        ReleaseCapture, SetCapture, SetFocus, VK_ESCAPE,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        CallNextHookEx, CreateWindowExW, DefWindowProcW, DispatchMessageW, GetClientRect,
        GetMessageW, GetSystemMetrics, GetWindowLongPtrW, LoadCursorW,
        PostMessageW, PostQuitMessage, RegisterClassW, SetForegroundWindow, SetWindowLongPtrW,
        SetWindowPos, SetWindowsHookExW, ShowWindow, TranslateMessage, UnhookWindowsHookEx,
        CREATESTRUCTW, GWLP_USERDATA, HHOOK, HWND_TOPMOST, IDC_CROSS, KBDLLHOOKSTRUCT, MSG,
        SM_CXSCREEN, SM_CYSCREEN, SWP_NOACTIVATE, SWP_SHOWWINDOW, SW_HIDE, WH_KEYBOARD_LL,
        WM_CREATE, WM_DESTROY, WM_KEYDOWN, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_PAINT,
        WM_RBUTTONUP, WM_SETCURSOR, WNDCLASSW, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
    };

    const CLASS_NAME: &str = "NibChatScreenshotOverlay";
    const ACCENT: u32 = 0x00b8e07e;

    struct Surface {
        dc: HDC,
        bitmap: HBITMAP,
        bits: *mut u8,
        previous: HGDIOBJ,
    }

    impl Surface {
        unsafe fn release(&mut self) {
            SelectObject(self.dc, self.previous);
            DeleteObject(self.bitmap as HGDIOBJ);
            DeleteDC(self.dc);
            self.bits = std::ptr::null_mut();
        }
    }

    struct Frame {
        width: i32,
        bright: Surface,
        dim: Surface,
    }

    struct Drag {
        origin: POINT,
        current: POINT,
    }

    struct State {
        app: AppHandle,
        hwnd: HWND,
        frame: Option<Frame>,
        drag: Option<Drag>,
        purpose: Option<String>,
        hook: HHOOK,
        restore_main: bool,
    }

    pub fn notify(handle: isize) -> bool {
        unsafe { PostMessageW(handle as HWND, super::WM_APP_BEGIN, 0, 0) != 0 }
    }

    pub fn run(app: AppHandle, ready: Sender<Result<(), String>>) {
        unsafe {
            let _ = SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);

            let class = wide(CLASS_NAME);
            let instance = GetModuleHandleW(std::ptr::null());
            let wndclass = WNDCLASSW {
                style: 0,
                lpfnWndProc: Some(wnd_proc),
                cbClsExtra: 0,
                cbWndExtra: 0,
                hInstance: instance,
                hIcon: std::ptr::null_mut(),
                hCursor: LoadCursorW(std::ptr::null_mut(), IDC_CROSS),
                hbrBackground: std::ptr::null_mut(),
                lpszMenuName: std::ptr::null(),
                lpszClassName: class.as_ptr(),
            };
            if RegisterClassW(&wndclass) == 0 {
                let _ = ready.send(Err("截图窗口类注册失败".into()));
                return;
            }

            let state = Box::new(State {
                app,
                hwnd: std::ptr::null_mut(),
                frame: None,
                drag: None,
                purpose: None,
                hook: std::ptr::null_mut(),
                restore_main: false,
            });
            let state_ptr = Box::into_raw(state);

            let hwnd = CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
                class.as_ptr(),
                std::ptr::null(),
                WS_POPUP,
                0,
                0,
                GetSystemMetrics(SM_CXSCREEN),
                GetSystemMetrics(SM_CYSCREEN),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                instance,
                state_ptr as *const std::ffi::c_void,
            );
            if hwnd.is_null() {
                drop(Box::from_raw(state_ptr));
                let _ = ready.send(Err("截图窗口创建失败".into()));
                return;
            }
            (*state_ptr).hwnd = hwnd;

            super::OVERLAY_HWND.store(hwnd as isize, Ordering::SeqCst);
            let _ = ready.send(Ok(()));

            let mut msg: MSG = std::mem::zeroed();
            while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
    }

    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().chain(std::iter::once(0)).collect()
    }

    unsafe fn state_of(hwnd: HWND) -> Option<&'static mut State> {
        let pointer = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut State;
        pointer.as_mut()
    }

    unsafe extern "system" fn wnd_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        match msg {
            WM_CREATE => {
                let create = &*(lparam as *const CREATESTRUCTW);
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, create.lpCreateParams as isize);
                0
            }
            super::WM_APP_BEGIN => {
                begin(hwnd);
                0
            }
            super::WM_APP_CANCEL => {
                cancel(hwnd);
                0
            }
            WM_PAINT => {
                paint(hwnd);
                0
            }
            WM_MOUSEMOVE => {
                on_move(hwnd, lparam);
                0
            }
            WM_LBUTTONDOWN => {
                on_down(hwnd, lparam);
                0
            }
            WM_LBUTTONUP => {
                on_up(hwnd);
                0
            }
            WM_RBUTTONUP => {
                cancel(hwnd);
                0
            }
            WM_KEYDOWN => {
                if wparam as u16 == VK_ESCAPE {
                    cancel(hwnd);
                    0
                } else {
                    DefWindowProcW(hwnd, msg, wparam, lparam)
                }
            }
            WM_SETCURSOR => {
                windows_sys::Win32::UI::WindowsAndMessaging::SetCursor(LoadCursorW(
                    std::ptr::null_mut(),
                    IDC_CROSS,
                ));
                1
            }
            windows_sys::Win32::UI::WindowsAndMessaging::WM_MOUSEACTIVATE => 1,
            WM_DESTROY => {
                let pointer = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut State;
                if !pointer.is_null() {
                    let mut state = Box::from_raw(pointer);
                    if let Some(mut frame) = state.frame.take() {
                        frame.bright.release();
                        frame.dim.release();
                    }
                    if !state.hook.is_null() {
                        UnhookWindowsHookEx(state.hook);
                    }
                }
                PostQuitMessage(0);
                0
            }
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }

    unsafe fn begin(hwnd: HWND) {
        let Some(state) = state_of(hwnd) else {
            return;
        };
        if state.frame.is_some() {
            return;
        }
        let Some(pending) = take_pending() else {
            return;
        };
        state.purpose = Some(pending.purpose);

        state.restore_main = pending.exclude_main;

        let frame = capture();
        if frame.is_none() {
            finish(state);
            let purpose = state.purpose.take().unwrap_or_default();
            let _ = state
                .app
                .emit("screenshot://cancelled", ShotCancel { purpose });
            return;
        }
        state.frame = frame;
        state.drag = None;
        install_escape_hook(state);

        SetWindowPos(
            hwnd,
            HWND_TOPMOST,
            0,
            0,
            GetSystemMetrics(SM_CXSCREEN),
            GetSystemMetrics(SM_CYSCREEN),
            SWP_SHOWWINDOW | SWP_NOACTIVATE,
        );
        InvalidateRect(hwnd, std::ptr::null(), 0);
        UpdateWindow(hwnd);
        SetForegroundWindow(hwnd);
        SetFocus(hwnd);
    }

    unsafe fn install_escape_hook(state: &mut State) {
        if !state.hook.is_null() {
            return;
        }
        state.hook = SetWindowsHookExW(WH_KEYBOARD_LL, Some(key_hook), std::ptr::null_mut(), 0);
    }

    /// 覆盖层未必抢得到前台键盘焦点，Esc 只能靠全局钩子兜住。
    unsafe extern "system" fn key_hook(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
        if code >= 0 {
            let info = &*(lparam as *const KBDLLHOOKSTRUCT);
            if info.vkCode == VK_ESCAPE as u32 && (wparam as u32) == WM_KEYDOWN {
                let handle = super::OVERLAY_HWND.load(Ordering::SeqCst);
                if handle != 0 {
                    PostMessageW(handle as HWND, super::WM_APP_CANCEL, 0, 0);
                }
                return 1;
            }
        }
        CallNextHookEx(std::ptr::null_mut(), code, wparam, lparam)
    }

    unsafe fn capture() -> Option<Frame> {
        let width = GetSystemMetrics(SM_CXSCREEN);
        let height = GetSystemMetrics(SM_CYSCREEN);
        if width <= 0 || height <= 0 {
            return None;
        }

        let screen = GetDC(std::ptr::null_mut());
        if screen.is_null() {
            return None;
        }
        let mut bright = create_surface(width, height);
        let mut dim = create_surface(width, height);
        let copied = match bright.as_ref() {
            Some(surface) => BitBlt(surface.dc, 0, 0, width, height, screen, 0, 0, SRCCOPY),
            None => 0,
        };
        ReleaseDC(std::ptr::null_mut(), screen);
        if copied == 0 || bright.is_none() || dim.is_none() {
            if let Some(surface) = bright.as_mut() {
                surface.release();
            }
            if let Some(surface) = dim.as_mut() {
                surface.release();
            }
            return None;
        }
        let (bright, dim) = (bright.unwrap(), dim.unwrap());

        let count = (width as usize) * (height as usize);
        for index in 0..count {
            let offset = index * 4;
            let b = *bright.bits.add(offset) as u32;
            let g = *bright.bits.add(offset + 1) as u32;
            let r = *bright.bits.add(offset + 2) as u32;
            *dim.bits.add(offset) = (b * 55 / 100) as u8;
            *dim.bits.add(offset + 1) = (g * 55 / 100) as u8;
            *dim.bits.add(offset + 2) = (r * 55 / 100) as u8;
            *dim.bits.add(offset + 3) = 255;
        }

        Some(Frame { width, bright, dim })
    }

    unsafe fn create_surface(width: i32, height: i32) -> Option<Surface> {
        let screen = GetDC(std::ptr::null_mut());
        let dc = CreateCompatibleDC(screen);
        ReleaseDC(std::ptr::null_mut(), screen);
        if dc.is_null() {
            return None;
        }

        let mut info: BITMAPINFO = std::mem::zeroed();
        info.bmiHeader = BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: width,
            biHeight: -height,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB,
            ..std::mem::zeroed()
        };
        let mut bits: *mut std::ffi::c_void = std::ptr::null_mut();
        let bitmap = CreateDIBSection(dc, &info, DIB_RGB_COLORS, &mut bits, std::ptr::null_mut(), 0);
        if bitmap.is_null() || bits.is_null() {
            DeleteDC(dc);
            return None;
        }
        let previous = SelectObject(dc, bitmap as HGDIOBJ);
        Some(Surface {
            dc,
            bitmap,
            bits: bits as *mut u8,
            previous,
        })
    }

    unsafe fn paint(hwnd: HWND) {
        let Some(state) = state_of(hwnd) else {
            return;
        };
        let mut ps: PAINTSTRUCT = std::mem::zeroed();
        let hdc = BeginPaint(hwnd, &mut ps);
        let Some(frame) = state.frame.as_ref() else {
            EndPaint(hwnd, &ps);
            return;
        };

        let mut client: RECT = std::mem::zeroed();
        GetClientRect(hwnd, &mut client);
        let area = ps.rcPaint;

        BitBlt(
            hdc,
            area.left,
            area.top,
            area.right - area.left,
            area.bottom - area.top,
            frame.dim.dc,
            area.left,
            area.top,
            SRCCOPY,
        );

        match state.drag.as_ref() {
            Some(drag) => {
                let selection = normalized(drag);
                let left = selection.left.max(area.left);
                let top = selection.top.max(area.top);
                let right = selection.right.min(area.right);
                let bottom = selection.bottom.min(area.bottom);
                if right > left && bottom > top {
                    BitBlt(
                        hdc,
                        left,
                        top,
                        right - left,
                        bottom - top,
                        frame.bright.dc,
                        left,
                        top,
                        SRCCOPY,
                    );
                }
                draw_border(hdc, selection);
                draw_size_label(hdc, selection);
            }
            None => draw_hint(hdc, &client),
        }

        EndPaint(hwnd, &ps);
    }

    fn normalized(drag: &Drag) -> RECT {
        RECT {
            left: drag.origin.x.min(drag.current.x),
            top: drag.origin.y.min(drag.current.y),
            right: drag.origin.x.max(drag.current.x),
            bottom: drag.origin.y.max(drag.current.y),
        }
    }

    unsafe fn draw_border(hdc: HDC, rect: RECT) {
        let pen = CreatePen(PS_SOLID, 2, ACCENT);
        let previous_brush = SelectObject(hdc, GetStockObject(NULL_BRUSH));
        let previous_pen = SelectObject(hdc, pen as HGDIOBJ);
        Rectangle(hdc, rect.left, rect.top, rect.right, rect.bottom);
        SelectObject(hdc, previous_pen);
        SelectObject(hdc, previous_brush);
        DeleteObject(pen as HGDIOBJ);
    }

    unsafe fn draw_size_label(hdc: HDC, rect: RECT) {
        let text = format!(
            "{} × {}",
            (rect.right - rect.left).max(0),
            (rect.bottom - rect.top).max(0)
        );
        let mut label = RECT {
            left: rect.left,
            top: if rect.top >= 28 {
                rect.top - 26
            } else {
                rect.top + 4
            },
            right: rect.left + 110,
            bottom: 0,
        };
        label.bottom = label.top + 22;

        let brush = CreateSolidBrush(0x00101010);
        FillRect(hdc, &label, brush);
        DeleteObject(brush as HGDIOBJ);

        SetBkMode(hdc, TRANSPARENT as i32);
        SetTextColor(hdc, ACCENT);
        DrawTextW(
            hdc,
            wide(&text).as_ptr(),
            -1,
            &mut label,
            DT_LEFT | DT_SINGLELINE | DT_VCENTER,
        );
    }

    unsafe fn draw_hint(hdc: HDC, client: &RECT) {
        let text = "拖动鼠标框选要截取的区域 · Esc 取消";
        let height = 30;
        let top = (client.bottom * 9 / 10) - height / 2;

        let mut text_rect = RECT {
            left: 0,
            top,
            right: 0,
            bottom: top + height,
        };
        DrawTextW(
            hdc,
            wide(text).as_ptr(),
            -1,
            &mut text_rect,
            DT_CALCRECT | DT_SINGLELINE | DT_NOPREFIX,
        );

        // 底部居中的小胶囊，免得文字直接压在桌面内容上看不清。
        let pad = 18;
        let plate = RECT {
            left: (client.right - text_rect.right) / 2,
            top: top - 8,
            right: (client.right + text_rect.right) / 2,
            bottom: top + height + 8,
        };
        let brush = CreateSolidBrush(0x00202020);
        let previous_brush = SelectObject(hdc, brush as HGDIOBJ);
        windows_sys::Win32::Graphics::Gdi::RoundRect(
            hdc,
            plate.left,
            plate.top,
            plate.right,
            plate.bottom,
            pad,
            pad,
        );
        SelectObject(hdc, previous_brush);
        DeleteObject(brush as HGDIOBJ);

        let mut rect = RECT {
            left: plate.left,
            top,
            right: plate.right,
            bottom: top + height,
        };
        SetBkMode(hdc, TRANSPARENT as i32);
        SetTextColor(hdc, 0x00f0f0f0);
        DrawTextW(
            hdc,
            wide(text).as_ptr(),
            -1,
            &mut rect,
            DT_CENTER | DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX,
        );
    }

    unsafe fn on_down(hwnd: HWND, lparam: LPARAM) {
        let Some(state) = state_of(hwnd) else {
            return;
        };
        if state.frame.is_none() || state.drag.is_some() {
            return;
        }
        let point = point_of(lparam);
        state.drag = Some(Drag {
            origin: point,
            current: point,
        });
        SetCapture(hwnd);
        // 提示文字在底部，拖动只重画选区附近，不整屏刷一次会留下残影。
        InvalidateRect(hwnd, std::ptr::null(), 0);
        UpdateWindow(hwnd);
    }

    unsafe fn on_move(hwnd: HWND, lparam: LPARAM) {
        let Some(state) = state_of(hwnd) else {
            return;
        };
        let Some(drag) = state.drag.as_mut() else {
            return;
        };
        let before = normalized(drag);
        drag.current = point_of(lparam);
        let after = normalized(drag);
        invalidate_union(hwnd, before, after);
    }

    unsafe fn on_up(hwnd: HWND) {
        let Some(state) = state_of(hwnd) else {
            return;
        };
        let Some(drag) = state.drag.take() else {
            return;
        };
        ReleaseCapture();

        let selection = normalized(&drag);
        if selection.right - selection.left < 4 || selection.bottom - selection.top < 4 {
            InvalidateRect(hwnd, std::ptr::null(), 0);
            UpdateWindow(hwnd);
            return;
        }
        complete(hwnd, selection);
    }

    unsafe fn invalidate_union(hwnd: HWND, first: RECT, second: RECT) {
        let rect = RECT {
            left: first.left.min(second.left) - 4,
            top: first.top.min(second.top) - 30,
            right: first.right.max(second.right) + 4,
            bottom: first.bottom.max(second.bottom) + 4,
        };
        InvalidateRect(hwnd, &rect, 0);
        UpdateWindow(hwnd);
    }

    fn point_of(lparam: LPARAM) -> POINT {
        let x = (lparam & 0xffff) as i16 as i32;
        let y = ((lparam >> 16) & 0xffff) as i16 as i32;
        POINT { x, y }
    }

    unsafe fn complete(hwnd: HWND, selection: RECT) {
        let Some(state) = state_of(hwnd) else {
            return;
        };
        let Some(frame) = state.frame.as_ref() else {
            return;
        };
        let width = (selection.right - selection.left) as u32;
        let height = (selection.bottom - selection.top) as u32;

        let rgba = crop_bgra(frame.bright.bits, frame.width, selection);

        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|value| value.as_millis())
            .unwrap_or(0);
        let path = std::env::temp_dir().join(format!("nibchat-shot-{stamp}.png"));

        use image::ImageEncoder;
        // 截图写完马上就要读回来发翻译，压缩比换不到任何收益：
        // 默认的 Fast 压缩 1200×900 要 600ms，不压缩只要 36ms。
        let mut png = Vec::new();
        let written = image::codecs::png::PngEncoder::new_with_quality(
            &mut png,
            image::codecs::png::CompressionType::Uncompressed,
            image::codecs::png::FilterType::NoFilter,
        )
        .write_image(&rgba, width, height, image::ExtendedColorType::Rgba8)
        .is_ok()
            && std::fs::write(&path, &png).is_ok();

        let purpose = state.purpose.take().unwrap_or_default();
        finish(state);
        if written {
            let _ = state.app.emit(
                "screenshot://done",
                ShotResult {
                    purpose,
                    path: path.display().to_string(),
                    width,
                    height,
                },
            );
        } else {
            let _ = state
                .app
                .emit("screenshot://cancelled", ShotCancel { purpose });
        }
    }

    /// 从整屏 BGRA 里裁出选区并换成 RGBA。按行直写切片，
    /// 比逐像素 extend_from_slice 快五倍以上。
    unsafe fn crop_bgra(bits: *const u8, stride_px: i32, selection: RECT) -> Vec<u8> {
        let width = (selection.right - selection.left) as usize;
        let height = (selection.bottom - selection.top) as usize;
        let stride = stride_px as usize * 4;
        let row_bytes = width * 4;
        let mut out = vec![0u8; row_bytes * height];

        for row in 0..height {
            let source_offset = (selection.top as usize + row) * stride
                + selection.left as usize * 4;
            let source = std::slice::from_raw_parts(bits.add(source_offset), row_bytes);
            let target = &mut out[row * row_bytes..][..row_bytes];
            for x in 0..width {
                target[x * 4] = source[x * 4 + 2];
                target[x * 4 + 1] = source[x * 4 + 1];
                target[x * 4 + 2] = source[x * 4];
                target[x * 4 + 3] = 255;
            }
        }
        out
    }

    unsafe fn cancel(hwnd: HWND) {
        let Some(state) = state_of(hwnd) else {
            return;
        };
        let purpose = state.purpose.take().unwrap_or_default();
        finish(state);
        if !purpose.is_empty() {
            let _ = state
                .app
                .emit("screenshot://cancelled", ShotCancel { purpose });
        }
    }

    unsafe fn finish(state: &mut State) {
        state.drag = None;
        if let Some(mut frame) = state.frame.take() {
            frame.bright.release();
            frame.dim.release();
        }
        if !state.hook.is_null() {
            UnhookWindowsHookEx(state.hook);
            state.hook = std::ptr::null_mut();
        }
        ShowWindow(state.hwnd, SW_HIDE);
        // 覆盖层结束时一定要恢复全局快捷键，否则截图之后再按都没反应。
        let _ = crate::app::shortcuts::suspend(&state.app, false);
        if state.restore_main {
            state.restore_main = false;
            super::restore_main_window(&state.app);
        }
    }
}
