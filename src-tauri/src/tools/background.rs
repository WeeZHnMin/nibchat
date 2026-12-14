//! 后台命令任务。
//!
//! `run_command` 默认同步等待；模型传 `background: true` 时改成启动即返回任务 id，
//! 之后靠 `task_status` / `stop_task` 控制。这样模型可以在命令跑着的时候继续说话，
//! 而不是交出去就失联。

use serde::Serialize;
use std::collections::HashMap;
use std::process::Stdio;
use std::sync::atomic::{AtomicU8, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::Command;

const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Phase {
    Running = 0,
    Exited = 1,
    Stopped = 2,
}

struct Task {
    phase: AtomicU8,
    pid: AtomicU32,
    /// 进程退出码，未知时保持 -1。
    code: Mutex<Option<i32>>,
    output: Mutex<String>,
    child: Mutex<Option<tokio::process::Child>>,
}

impl Task {
    fn new() -> Self {
        Self {
            phase: AtomicU8::new(Phase::Running as u8),
            pid: AtomicU32::new(0),
            code: Mutex::new(None),
            output: Mutex::new(String::new()),
            child: Mutex::new(None),
        }
    }

    fn phase(&self) -> Phase {
        match self.phase.load(Ordering::SeqCst) {
            1 => Phase::Exited,
            2 => Phase::Stopped,
            _ => Phase::Running,
        }
    }
}

fn tasks() -> &'static Mutex<HashMap<String, Arc<Task>>> {
    static TASKS: OnceLock<Mutex<HashMap<String, Arc<Task>>>> = OnceLock::new();
    TASKS.get_or_init(|| Mutex::new(HashMap::new()))
}

fn next_id() -> String {
    static COUNTER: AtomicU32 = AtomicU32::new(1);
    format!("task-{}", COUNTER.fetch_add(1, Ordering::SeqCst))
}

/// 启动一条后台命令，立刻返回任务 id。
pub fn spawn(
    program: &str,
    args: &[String],
    cwd: Option<&str>,
) -> Result<String, String> {
    let mut command = Command::new(program);
    command
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(false);
    if let Some(directory) = cwd.filter(|value| !value.trim().is_empty()) {
        if !std::path::Path::new(directory).is_dir() {
            return Err(format!("工作目录不存在: {directory}"));
        }
        command.current_dir(directory);
    }
    // release 版没有控制台，不设这个标志每跑一条命令都会闪一个黑窗。
    #[cfg(windows)]
    {
        command.creation_flags(CREATE_NO_WINDOW);
    }

    let mut child = command
        .spawn()
        .map_err(|error| format!("启动失败: {error}"))?;
    let pid = child.id().unwrap_or(0);
    let task = Arc::new(Task::new());
    task.pid.store(pid, Ordering::SeqCst);

    if let Some(stdout) = child.stdout.take() {
        let sink = task.clone();
        tokio::spawn(async move {
            let mut lines = BufReader::new(stdout).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                if let Ok(mut text) = sink.output.lock() {
                    text.push_str(&line);
                    text.push('\n');
                }
            }
        });
    }
    if let Some(stderr) = child.stderr.take() {
        let sink = task.clone();
        tokio::spawn(async move {
            let mut lines = BufReader::new(stderr).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                if let Ok(mut text) = sink.output.lock() {
                    text.push_str(&line);
                    text.push('\n');
                }
            }
        });
    }

    if let Ok(mut slot) = task.child.lock() {
        *slot = Some(child);
    }

    // 等退出单独跑：拿到退出码就记下来，不阻塞调用方。
    let waiter = task.clone();
    tokio::spawn(async move {
        loop {
            let mut taken = None;
            if let Ok(mut slot) = waiter.child.lock() {
                if let Some(child) = slot.as_mut() {
                    match child.try_wait() {
                        Ok(Some(status)) => {
                            if let Ok(mut code) = waiter.code.lock() {
                                *code = Some(status.code().unwrap_or(-1));
                            }
                            taken = slot.take();
                            // 只有没被 stop 过的才算“自然退出”，否则会盖掉 stopped。
                            let _ = waiter.phase.compare_exchange(
                                Phase::Running as u8,
                                Phase::Exited as u8,
                                Ordering::SeqCst,
                                Ordering::SeqCst,
                            );
                        }
                        Ok(None) => {}
                        Err(_) => {
                            taken = slot.take();
                            let _ = waiter.phase.compare_exchange(
                                Phase::Running as u8,
                                Phase::Exited as u8,
                                Ordering::SeqCst,
                                Ordering::SeqCst,
                            );
                        }
                    }
                }
            }
            drop(taken);
            if waiter.phase() != Phase::Running {
                return;
            }
            tokio::time::sleep(std::time::Duration::from_millis(120)).await;
        }
    });

    let id = next_id();
    tasks()
        .lock()
        .map_err(|error| error.to_string())?
        .insert(id.clone(), task);
    Ok(id)
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskSnapshot {
    pub id: String,
    pub state: &'static str,
    pub running: bool,
    pub code: Option<i32>,
    pub output: String,
}

/// 查任务状态和到目前为止的输出。
pub fn status(id: &str) -> Result<TaskSnapshot, String> {
    let task = {
        let map = tasks().lock().map_err(|error| error.to_string())?;
        map.get(id).cloned()
    }
    .ok_or_else(|| format!("没有这个任务：{id}"))?;

    let phase = task.phase();
    let code = task.code.lock().ok().and_then(|guard| *guard);
    let output = task.output.lock().map(|text| text.clone()).unwrap_or_default();
    Ok(TaskSnapshot {
        id: id.to_string(),
        state: match phase {
            Phase::Running => "running",
            Phase::Exited => "exited",
            Phase::Stopped => "stopped",
        },
        running: phase == Phase::Running,
        code,
        output,
    })
}

/// 停止任务：杀掉整棵进程树，并把已有输出留下来。
pub fn stop(id: &str) -> Result<String, String> {
    let task = {
        let map = tasks().lock().map_err(|error| error.to_string())?;
        map.get(id).cloned()
    }
    .ok_or_else(|| format!("没有这个任务：{id}"))?;

    if task.phase() != Phase::Running {
        return Ok("任务已经结束，无需停止".into());
    }
    task.phase.store(Phase::Stopped as u8, Ordering::SeqCst);

    let pid = task.pid.load(Ordering::SeqCst);
    kill_tree(pid);

    let output = task.output.lock().map(|text| text.clone()).unwrap_or_default();
    let tail: String = output.chars().rev().take(2000).collect::<String>().chars().rev().collect();
    if tail.trim().is_empty() {
        Ok(format!("已停止 {id}"))
    } else {
        Ok(format!("已停止 {id}。停止前的最后输出：\n{tail}"))
    }
}


/// 列出还在跑的任务。
pub fn running_ids() -> Vec<String> {
    let Ok(map) = tasks().lock() else {
        return Vec::new();
    };
    let mut ids: Vec<String> = map
        .iter()
        .filter(|(_, task)| task.phase() == Phase::Running)
        .map(|(id, _)| id.clone())
        .collect();
    ids.sort();
    ids
}

fn kill_tree(pid: u32) {
    #[cfg(windows)]
    if pid != 0 {
        // /T 连子孙进程一起杀，/F 强制——只杀直接子进程会留下 python 之类的孙子进程。
        let _ = std::process::Command::new("taskkill")
            .args(["/PID", &pid.to_string(), "/T", "/F"])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
    #[cfg(not(windows))]
    let _ = pid;
}

/// 还在跑的任务摘要。注入 system prompt，让模型知道该去查哪个。
///
/// 没有任务时返回 None，调用方就不用往 prompt 里塞空话。
pub fn pending_note() -> Option<String> {
    let running = running_ids();
    if running.is_empty() {
        return None;
    }
    Some(format!(
        "【后台任务】正在运行：{}。
用户可能随时要求中止，届时用 stop_task 结束；
要知道进度或取完整输出，用 task_status 查。",
        running.join("、")
    ))
}

/// 命令行的程序名和参数：PowerShell 和 cmd 各自的包装。
pub fn powershell_command(script: &str) -> (String, Vec<String>) {
    let encoded = encode_powershell(script);
    (
        "powershell".into(),
        vec![
            "-NoProfile".into(),
            "-NonInteractive".into(),
            "-EncodedCommand".into(),
            encoded,
        ],
    )
}

#[cfg(windows)]
pub fn shell_command(command: &str) -> (String, Vec<String>) {
    ("cmd".into(), vec!["/C".into(), command.into()])
}

#[cfg(not(windows))]
pub fn shell_command(command: &str) -> (String, Vec<String>) {
    ("/bin/sh".into(), vec!["-c".into(), command.into()])
}

pub fn encode_powershell(script: &str) -> String {
    use base64::Engine;
    let bytes: Vec<u8> = script
        .encode_utf16()
        .flat_map(|unit| unit.to_le_bytes())
        .collect();
    base64::engine::general_purpose::STANDARD.encode(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spawn_sleep(seconds: u32) -> String {
        let (program, args) = powershell_command(&format!("Start-Sleep -Seconds {seconds}"));
        spawn(&program, &args, None).expect("后台任务应能启动")
    }

    /// 进 runtime 上下文：spawn 内部用 tokio::spawn / tokio::process，需要 reactor。
    fn with_runtime<T>(body: impl FnOnce() -> T) -> T {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .expect("runtime");
        let _guard = runtime.enter();
        body()
    }

    #[test]
    fn spawn_returns_immediately_with_an_id() {
        with_runtime(|| {
        let started = std::time::Instant::now();
        let id = spawn_sleep(30);
        assert!(id.starts_with("task-"), "任务 id 形如 task-N：{id}");
        assert!(
            started.elapsed() < std::time::Duration::from_secs(5),
            "启动不该等待命令跑完，实际 {:?}",
            started.elapsed()
        );
        let _ = stop(&id);
        });
    }

    #[test]
    fn status_reports_running_then_stopped() {
        with_runtime(|| {
        let id = spawn_sleep(30);
        let running = status(&id).expect("能查到状态");
        assert!(running.running, "刚启动应该在跑：{running:?}");

        stop(&id).expect("应能停止");
        std::thread::sleep(std::time::Duration::from_millis(400));
        let stopped = status(&id).expect("停止后仍能查");
        assert!(!stopped.running, "停止后不该还在跑");
        assert_eq!(stopped.state, "stopped");
        });
    }

    #[test]
    fn unknown_task_is_reported() {
        assert!(status("task-nonexistent").is_err());
        assert!(stop("task-nonexistent").is_err());
    }
}
