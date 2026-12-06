use serde::Serialize;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ClipboardImage {
    pub width: u32,
    pub height: u32,
    pub pixels: String,
}

fn encode_base64(bytes: &[u8]) -> String {
    use base64::Engine;
    base64::engine::general_purpose::STANDARD.encode(bytes)
}

#[cfg(windows)]
fn launch_snipping_tool() -> Result<(), String> {
    use windows_sys::Win32::UI::Shell::ShellExecuteW;
    use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

    // 直接用 ShellExecute 打开 ms-screenclip:，不经 cmd。
    // 走 `cmd /C start` 会在 release（无控制台）里闪一个黑窗，还偶尔把 cmd 卡住。
    let operation: Vec<u16> = "open\0".encode_utf16().collect();
    let target: Vec<u16> = "ms-screenclip:\0".encode_utf16().collect();
    let result = unsafe {
        ShellExecuteW(
            std::ptr::null_mut(),
            operation.as_ptr(),
            target.as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            SW_SHOWNORMAL as i32,
        )
    };
    // ShellExecuteW 返回值 > 32 表示成功。
    if (result as isize) <= 32 {
        return Err("无法打开系统截图工具".into());
    }
    Ok(())
}

#[cfg(not(windows))]
fn launch_snipping_tool() -> Result<(), String> {
    Err("当前平台还不支持截图，请把图片拖进窗口或粘贴".into())
}

/// 读剪贴板里的纯文本。没有文本就返回空串。
///
/// 不直接用 `navigator.clipboard.readText()`：它要求 document 处于焦点状态，
/// 而右键菜单弹出的那一刻焦点未必还在页面上（实测报 NotAllowedError）。
#[cfg(windows)]
#[tauri::command]
pub fn read_clipboard_text() -> Result<String, String> {
    use windows_sys::Win32::Foundation::HANDLE;
    use windows_sys::Win32::System::DataExchange::{
        CloseClipboard, GetClipboardData, IsClipboardFormatAvailable, OpenClipboard,
    };
    use windows_sys::Win32::System::Memory::{GlobalLock, GlobalUnlock};

    const CF_UNICODETEXT: u32 = 13;

    struct Guard;
    impl Drop for Guard {
        fn drop(&mut self) {
            unsafe { CloseClipboard() };
        }
    }

    unsafe {
        if IsClipboardFormatAvailable(CF_UNICODETEXT) == 0 {
            return Ok(String::new());
        }
        if OpenClipboard(std::ptr::null_mut()) == 0 {
            return Err("无法打开剪贴板".into());
        }
        let _guard = Guard;
        let handle: HANDLE = GetClipboardData(CF_UNICODETEXT);
        if handle.is_null() {
            return Ok(String::new());
        }
        let wide = GlobalLock(handle) as *const u16;
        if wide.is_null() {
            return Ok(String::new());
        }
        let mut len = 0usize;
        while *wide.add(len) != 0 {
            len += 1;
        }
        let text = String::from_utf16_lossy(std::slice::from_raw_parts(wide, len));
        GlobalUnlock(handle);
        Ok(text)
    }
}

/// 把纯文本写进剪贴板。
#[cfg(windows)]
#[tauri::command]
pub fn copy_text_to_clipboard(text: String) -> Result<(), String> {
    use windows_sys::Win32::Foundation::{GlobalFree, HANDLE};
    use windows_sys::Win32::System::DataExchange::{
        CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData,
    };
    use windows_sys::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};

    const CF_UNICODETEXT: u32 = 13;

    struct Guard;
    impl Drop for Guard {
        fn drop(&mut self) {
            unsafe { CloseClipboard() };
        }
    }

    unsafe {
        if OpenClipboard(std::ptr::null_mut()) == 0 {
            return Err("无法打开剪贴板".into());
        }
        let _guard = Guard;

        let wide: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
        let handle = GlobalAlloc(GMEM_MOVEABLE, wide.len() * 2);
        if handle.is_null() {
            return Err("分配剪贴板内存失败".into());
        }
        let dst = GlobalLock(handle) as *mut u16;
        if dst.is_null() {
            GlobalFree(handle);
            return Err("锁定剪贴板内存失败".into());
        }
        std::ptr::copy_nonoverlapping(wide.as_ptr(), dst, wide.len());
        GlobalUnlock(handle);

        EmptyClipboard();
        if SetClipboardData(CF_UNICODETEXT, handle as HANDLE).is_null() {
            GlobalFree(handle);
            return Err("写入剪贴板失败".into());
        }
        // 写入成功后这块内存归系统所有，不能再自己释放。
        Ok(())
    }
}

#[cfg(not(windows))]
#[tauri::command]
pub fn read_clipboard_text() -> Result<String, String> {
    Ok(String::new())
}

#[cfg(not(windows))]
#[tauri::command]
pub fn copy_text_to_clipboard(_text: String) -> Result<(), String> {
    Err("当前平台还不支持写剪贴板".into())
}

#[tauri::command]
pub fn clipboard_has_image() -> bool {
    #[cfg(windows)]    unsafe {
        use windows_sys::Win32::System::DataExchange::IsClipboardFormatAvailable;
        IsClipboardFormatAvailable(2) != 0
    }
    #[cfg(not(windows))]
    false
}

#[tauri::command]
pub fn read_clipboard_image() -> Result<ClipboardImage, String> {
    let image = read_clipboard()?;
    Ok(ClipboardImage {
        width: image.width(),
        height: image.height(),
        pixels: encode_base64(image.as_raw()),
    })
}

#[tauri::command]
pub fn copy_image_to_clipboard(png: String) -> Result<(), String> {
    use base64::Engine;
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(png.as_bytes())
        .map_err(|error| format!("图片数据无效: {error}"))?;
    let image = image::load_from_memory(&bytes)
        .map_err(|error| format!("无法解析图片: {error}"))?
        .to_rgba8();
    write_clipboard(&image)
}

#[cfg(windows)]
fn write_clipboard(image: &image::RgbaImage) -> Result<(), String> {
    use windows_sys::Win32::Foundation::LocalFree;
    use windows_sys::Win32::Graphics::Gdi::{BITMAPINFOHEADER, BI_RGB};
    use windows_sys::Win32::System::DataExchange::{
        CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData,
    };
    use windows_sys::Win32::System::Memory::{LocalAlloc, LMEM_MOVEABLE};

    const CF_DIB: u32 = 8;

    let width = image.width() as i32;
    let height = image.height() as i32;
    if width <= 0 || height <= 0 {
        return Err("图片尺寸无效".into());
    }

    let stride = width as usize * 4;
    let pixel_bytes = stride * height as usize;
    let header_size = std::mem::size_of::<BITMAPINFOHEADER>();
    let total = header_size + pixel_bytes;

    unsafe {
        let global = LocalAlloc(LMEM_MOVEABLE, total);
        if global.is_null() {
            return Err("内存分配失败".into());
        }
        let base = global as *mut u8;

        let header = base as *mut BITMAPINFOHEADER;
        std::ptr::write_bytes(base, 0, header_size);
        (*header).biSize = header_size as u32;
        (*header).biWidth = width;
        (*header).biHeight = -height;
        (*header).biPlanes = 1;
        (*header).biBitCount = 32;
        (*header).biCompression = BI_RGB;
        (*header).biSizeImage = pixel_bytes as u32;

        let pixels = base.add(header_size);
        for (index, source) in image.as_raw().chunks_exact(4).enumerate() {
            let target = pixels.add(index * 4);
            *target = source[2];
            *target.add(1) = source[1];
            *target.add(2) = source[0];
            *target.add(3) = 255;
        }

        if OpenClipboard(std::ptr::null_mut()) == 0 {
            LocalFree(global);
            return Err("无法打开剪贴板".into());
        }
        let ok = EmptyClipboard() != 0 && !SetClipboardData(CF_DIB, global).is_null();
        CloseClipboard();
        if !ok {
            LocalFree(global);
            return Err("写入剪贴板失败".into());
        }
    }
    Ok(())
}

#[tauri::command]
pub async fn capture_with_snipping_tool() -> Result<ClipboardImage, String> {
    let baseline = clipboard_sequence();
    launch_snipping_tool()?;

    let mut seen_overlay = false;
    let mut gone_checks = 0;

    for tick in 0..900 {
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;

        if clipboard_sequence() != baseline {
            let image = read_clipboard()?;
            return Ok(ClipboardImage {
                width: image.width(),
                height: image.height(),
                pixels: encode_base64(image.as_raw()),
            });
        }

        if tick % 10 != 0 {
            continue;
        }

        if overlay_present() {
            seen_overlay = true;
            gone_checks = 0;
            continue;
        }

        if !seen_overlay {
            gone_checks += 1;
            if gone_checks >= 12 {
                return Err("截图工具未能启动，请重试".into());
            }
            continue;
        }

        gone_checks += 1;
        if gone_checks >= 2 {
            return Err("已取消截图".into());
        }
    }
    Err("截图超时（45 秒）".into())
}

#[cfg(not(windows))]
fn write_clipboard(_image: &image::RgbaImage) -> Result<(), String> {
    Err("当前平台还不支持把图片写入剪贴板".into())
}

#[cfg(windows)]
fn overlay_present() -> bool {    use windows_sys::core::BOOL;
    use windows_sys::Win32::Foundation::{HWND, LPARAM, TRUE};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GetWindowTextLengthW, GetWindowTextW, IsWindowVisible,
    };

    struct Search {
        found: bool,
    }

    unsafe extern "system" fn callback(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let search = &mut *(lparam as *mut Search);
        if IsWindowVisible(hwnd) == 0 {
            return TRUE;
        }
        let length = GetWindowTextLengthW(hwnd);
        if length <= 0 {
            return TRUE;
        }
        let mut buffer = vec![0u16; (length + 1) as usize];
        let written = GetWindowTextW(hwnd, buffer.as_mut_ptr(), buffer.len() as i32);
        if written <= 0 {
            return TRUE;
        }
        let title = String::from_utf16_lossy(&buffer[..written as usize]);
        if title.contains("Snipping Tool") || title.contains("截图") {
            search.found = true;
            return 0;
        }
        TRUE
    }

    let mut search = Search { found: false };
    unsafe {
        EnumWindows(Some(callback), &mut search as *mut _ as LPARAM);
    }
    search.found
}

#[cfg(not(windows))]
fn overlay_present() -> bool {
    false
}

#[cfg(windows)]
pub(crate) fn clipboard_sequence() -> u32 {
    use windows_sys::Win32::System::DataExchange::GetClipboardSequenceNumber;
    unsafe { GetClipboardSequenceNumber() }
}

#[cfg(not(windows))]
pub(crate) fn clipboard_sequence() -> u32 {
    0
}

#[cfg(windows)]
fn read_clipboard() -> Result<image::RgbaImage, String> {
    use windows_sys::Win32::Foundation::HANDLE;
    use windows_sys::Win32::Graphics::Gdi::{
        CreateCompatibleDC, DeleteDC, GetDC, GetDIBits, GetObjectW, ReleaseDC, SelectObject,
        BITMAP, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS, HGDIOBJ,
    };
    use windows_sys::Win32::System::DataExchange::{
        CloseClipboard, GetClipboardData, IsClipboardFormatAvailable, OpenClipboard,
    };

    struct Guard;
    impl Drop for Guard {
        fn drop(&mut self) {
            unsafe { CloseClipboard() };
        }
    }

    unsafe {
        if IsClipboardFormatAvailable(2) == 0 {
            return Err("剪贴板里没有图片".into());
        }
        if OpenClipboard(std::ptr::null_mut()) == 0 {
            return Err("无法打开剪贴板".into());
        }
        let _guard = Guard;
        let handle: HANDLE = GetClipboardData(2);
        if handle.is_null() {
            return Err("剪贴板里没有图片".into());
        }
        let mut bitmap: BITMAP = std::mem::zeroed();
        if GetObjectW(
            handle,
            std::mem::size_of::<BITMAP>() as i32,
            &mut bitmap as *mut _ as *mut _,
        ) == 0
        {
            return Err("无法读取剪贴板位图".into());
        }
        let (width, height) = (bitmap.bmWidth, bitmap.bmHeight);
        if width <= 0 || height <= 0 {
            return Err("剪贴板图片尺寸无效".into());
        }
        let screen = GetDC(std::ptr::null_mut());
        let memory = CreateCompatibleDC(screen);
        let previous: HGDIOBJ = SelectObject(memory, handle as HGDIOBJ);
        let mut pixels = vec![0u8; (width as usize) * (height as usize) * 4];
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
        let lines = GetDIBits(
            memory,
            handle as HGDIOBJ,
            0,
            height as u32,
            pixels.as_mut_ptr().cast(),
            &mut info,
            DIB_RGB_COLORS,
        );
        SelectObject(memory, previous);
        DeleteDC(memory);
        ReleaseDC(std::ptr::null_mut(), screen);
        if lines == 0 {
            return Err("无法从剪贴板取像素".into());
        }
        for pixel in pixels.chunks_exact_mut(4) {
            pixel.swap(0, 2);
            pixel[3] = 255;
        }
        image::RgbaImage::from_raw(width as u32, height as u32, pixels)
            .ok_or_else(|| "无法构造图片".to_string())
    }
}

#[cfg(not(windows))]
fn read_clipboard() -> Result<image::RgbaImage, String> {
    Err("当前平台不支持读取剪贴板图片".into())
}
