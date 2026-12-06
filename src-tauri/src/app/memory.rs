//! 统计 NibChat 自身的内存占用。
//!
//! 界面跑在 WebView2 里，真正吃内存的是那几组 msedgewebview2.exe 子进程。
//! 所以从 nibchat.exe 出发递归收集后代，但只保留 msedgewebview2.exe——
//! powershell / node / MCP 等是模型临时拉起的，不算 NibChat 本身。
//!
//! 机器上还有 Windows 小组件、搜索等应用也在用 WebView2，它们不在本进程树里，
//! 自然不会算进来。

#[derive(Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MemoryUsage {
    pub total_mb: f64,
    pub main_mb: f64,
    pub webview_mb: f64,
    pub webview_count: usize,
}

#[tauri::command]
pub fn process_memory() -> Result<MemoryUsage, String> {
    imp::usage()
}

#[cfg(windows)]
mod imp {
    use super::MemoryUsage;
    use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W,
        TH32CS_SNAPPROCESS,
    };
    use windows_sys::Win32::System::ProcessStatus::{
        GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS,
    };
    use windows_sys::Win32::System::Threading::{
        OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_VM_READ,
    };

    const WEBVIEW_EXE: &str = "msedgewebview2.exe";

    fn exe_name(entry: &PROCESSENTRY32W) -> String {
        let len = entry
            .szExeFile
            .iter()
            .position(|&c| c == 0)
            .unwrap_or(entry.szExeFile.len());
        String::from_utf16_lossy(&entry.szExeFile[..len])
    }

    fn working_set_bytes(pid: u32) -> Option<usize> {
        unsafe {
            let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_VM_READ, 0, pid);
            if handle.is_null() {
                return None;
            }
            let mut counters: PROCESS_MEMORY_COUNTERS = std::mem::zeroed();
            counters.cb = std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32;
            let ok = GetProcessMemoryInfo(
                handle,
                &mut counters,
                std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32,
            );
            CloseHandle(handle);
            if ok == 0 {
                None
            } else {
                Some(counters.WorkingSetSize)
            }
        }
    }

    fn snapshot() -> Vec<(u32, u32, String)> {
        let mut list = Vec::new();
        unsafe {
            let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
            if snap == INVALID_HANDLE_VALUE || snap.is_null() {
                return list;
            }
            let mut entry: PROCESSENTRY32W = std::mem::zeroed();
            entry.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
            if Process32FirstW(snap, &mut entry) != 0 {
                loop {
                    list.push((entry.th32ProcessID, entry.th32ParentProcessID, exe_name(&entry)));
                    if Process32NextW(snap, &mut entry) == 0 {
                        break;
                    }
                }
            }
            CloseHandle(snap);
        }
        list
    }

    pub fn usage() -> Result<MemoryUsage, String> {
        let main_pid = std::process::id();
        let processes = snapshot();
        if processes.is_empty() {
            return Err("无法枚举进程".into());
        }

        // 从主进程出发，逐层收集后代 PID。
        let mut descendants: Vec<u32> = vec![main_pid];
        let mut cursor = 0;
        while cursor < descendants.len() {
            let parent = descendants[cursor];
            cursor += 1;
            for (pid, ppid, _) in &processes {
                if *ppid == parent && !descendants.contains(pid) {
                    descendants.push(*pid);
                }
            }
        }

        let mut webview_bytes = 0usize;
        let mut webview_count = 0usize;
        for (pid, _, name) in &processes {
            if *pid == main_pid || !descendants.contains(pid) {
                continue;
            }
            if !name.eq_ignore_ascii_case(WEBVIEW_EXE) {
                continue;
            }
            if let Some(bytes) = working_set_bytes(*pid) {
                webview_bytes += bytes;
                webview_count += 1;
            }
        }

        let main_bytes = working_set_bytes(main_pid).unwrap_or(0);
        let to_mb = |bytes: usize| (bytes as f64) / (1024.0 * 1024.0);
        let total = main_bytes + webview_bytes;

        Ok(MemoryUsage {
            total_mb: to_mb(total),
            main_mb: to_mb(main_bytes),
            webview_mb: to_mb(webview_bytes),
            webview_count,
        })
    }
}

#[cfg(not(windows))]
mod imp {
    use super::MemoryUsage;

    pub fn usage() -> Result<MemoryUsage, String> {
        Err("内存统计目前只支持 Windows".into())
    }
}
