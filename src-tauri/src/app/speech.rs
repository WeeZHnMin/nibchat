//! 朗读文本：走后端 `/api/tts/stream` 流式合成，按帧把 WAV 推给前端边收边播。
//!
//! 接口用固定 API Key 鉴权（`NIBCHAT_TTS_API_KEY`，构建期或运行期环境变量）。
//! 在线服务不可用时回退系统 SAPI（仅 Windows）。

use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use base64::Engine as _;
use serde::Serialize;
use tauri::{AppHandle, Emitter};

const TTS_API_KEY_ENV: &str = "NIBCHAT_TTS_API_KEY";
const CONNECT_TIMEOUT_SECS: u64 = 10;
const REQUEST_TIMEOUT_SECS: u64 = 180;

static ACTIVE: OnceLock<Mutex<std::collections::HashSet<String>>> = OnceLock::new();

fn active() -> &'static Mutex<std::collections::HashSet<String>> {
    ACTIVE.get_or_init(|| Mutex::new(std::collections::HashSet::new()))
}

fn take_active(stream_id: &str) {
    if let Ok(mut set) = active().lock() {
        set.remove(stream_id);
    }
}

fn still_active(stream_id: &str) -> bool {
    active()
        .lock()
        .map(|set| set.contains(stream_id))
        .unwrap_or(false)
}

fn tts_api_key() -> String {
    std::env::var(TTS_API_KEY_ENV)
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .or_else(|| {
            option_env!("NIBCHAT_TTS_API_KEY")
                .map(|value| value.trim().to_string())
                .filter(|value| !value.is_empty())
        })
        .unwrap_or_default()
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct FramePayload {
    stream_id: String,
    index: u32,
    data: String,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct DonePayload {
    stream_id: String,
    engine: String,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct ErrorPayload {
    stream_id: String,
    message: String,
}

/// 开始朗读，立即返回 streamId；音频帧通过 `tts://frame` 事件推送。
#[tauri::command]
pub async fn speak_text(app: AppHandle, text: String) -> Result<String, String> {
    let content = text.trim().to_string();
    if content.is_empty() {
        return Err("没有可朗读的内容".into());
    }
    let stream_id = uuid::Uuid::new_v4().to_string();
    if let Ok(mut set) = active().lock() {
        set.insert(stream_id.clone());
    }
    let handle = app.clone();
    let id = stream_id.clone();
    tauri::async_runtime::spawn(async move {
        let result = stream_tts(&handle, &id, &content).await;
        if !still_active(&id) {
            take_active(&id);
            return;
        }
        if result.is_ok() {
            take_active(&id);
            let _ = handle.emit(
                "tts://done",
                DonePayload {
                    stream_id: id,
                    engine: "tts".into(),
                },
            );
            return;
        }
        if let Err(reason) = &result {
            eprintln!("[speech] 在线合成失败，回退系统语音：{reason}");
        }
        let fallback = fallback_sapi(&handle, &content).await;
        if !still_active(&id) {
            take_active(&id);
            return;
        }
        take_active(&id);
        match fallback {
            Ok(()) => {
                let _ = handle.emit(
                    "tts://done",
                    DonePayload {
                        stream_id: id,
                        engine: "sapi".into(),
                    },
                );
            }
            Err(message) => {
                let _ = handle.emit(
                    "tts://error",
                    ErrorPayload {
                        stream_id: id,
                        message,
                    },
                );
            }
        }
    });
    Ok(stream_id)
}

/// 停止本次朗读：后端停止继续读取音频流。
#[tauri::command]
pub fn stop_speech(stream_id: String) -> Result<(), String> {
    take_active(&stream_id);
    Ok(())
}

async fn stream_tts(app: &AppHandle, stream_id: &str, text: &str) -> Result<(), String> {
    use futures_util::StreamExt;

    let key = tts_api_key();
    if key.is_empty() {
        return Err(format!("未配置 {TTS_API_KEY_ENV}"));
    }
    let base = crate::feature::account::server_base(app);
    let url = format!("{}/api/tts/stream", base.trim_end_matches('/'));
    let client = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(CONNECT_TIMEOUT_SECS))
        .timeout(Duration::from_secs(REQUEST_TIMEOUT_SECS))
        .build()
        .map_err(|error| error.to_string())?;
    let response = client
        .post(&url)
        .header("X-API-Key", key)
        .json(&serde_json::json!({ "text": text, "format": "wav" }))
        .send()
        .await
        .map_err(|error| format!("连接语音服务失败：{error}"))?;
    let status = response.status();
    if !status.is_success() {
        let body = response.text().await.unwrap_or_default();
        let brief: String = body.chars().take(200).collect();
        return Err(format!("语音服务返回 {status}：{brief}"));
    }

    let mut buf: Vec<u8> = Vec::new();
    let mut index: u32 = 0;
    let mut stream = response.bytes_stream();
    while let Some(chunk) = stream.next().await {
        if !still_active(stream_id) {
            return Ok(());
        }
        let chunk = chunk.map_err(|error| format!("读取音频流失败：{error}"))?;
        buf.extend_from_slice(&chunk);
        for payload in drain_frames(&mut buf) {
            if !still_active(stream_id) {
                return Ok(());
            }
            let data = base64::engine::general_purpose::STANDARD.encode(payload);
            let _ = app.emit(
                "tts://frame",
                FramePayload {
                    stream_id: stream_id.to_string(),
                    index,
                    data,
                },
            );
            index += 1;
        }
    }
    Ok(())
}

fn drain_frames(buf: &mut Vec<u8>) -> Vec<Vec<u8>> {
    let mut out = Vec::new();
    loop {
        if buf.len() < 4 {
            break;
        }
        let len = u32::from_le_bytes([buf[0], buf[1], buf[2], buf[3]]) as usize;
        if len == 0 || buf.len() < 4 + len {
            break;
        }
        out.push(buf[4..4 + len].to_vec());
        buf.drain(..4 + len);
    }
    out
}

async fn fallback_sapi(app: &AppHandle, text: &str) -> Result<(), String> {
    let _ = app;
    #[cfg(windows)]
    {
        let content = text.to_string();
        tauri::async_runtime::spawn_blocking(move || say_sapi(&content))
            .await
            .map_err(|error| error.to_string())?
    }
    #[cfg(not(windows))]
    {
        let _ = text;
        Err("在线语音不可用，当前平台也没有系统语音".into())
    }
}

#[cfg(windows)]
fn say_sapi(text: &str) -> Result<(), String> {
    let script = "Add-Type -AssemblyName System.Speech | Out-Null; \
         $s = New-Object System.Speech.Synthesis.SpeechSynthesizer; \
         $s.Speak($env:NIBCHAT_SPEAK_TEXT); \
         $s.Dispose()";
    let mut command = std::process::Command::new("powershell");
    command
        .args(["-NoProfile", "-NonInteractive", "-Command", script])
        .env("NIBCHAT_SPEAK_TEXT", text);

    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }

    let status = command.status().map_err(|error| error.to_string())?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("朗读进程返回 {status}"))
    }
}
