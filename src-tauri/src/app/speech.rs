//! 朗读文本。
//!
//! 优先用 Edge 在线神经语音（音质好），合成出 mp3 交给前端播放；联网失败或
//! 协议失效时回退到系统 SAPI 语音（音质差但离线可用）。
//!
//! 不用 WebView2 的 `speechSynthesis`（getVoices() 常为空），也不用 `tts` crate
//! （枚举不到完整语音包）。

use serde::Serialize;
use tauri::AppHandle;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SpeakResult {
    /// "edge"：已合成音频，前端按 path 播放；"sapi"：已由系统直接朗读完。
    pub engine: String,
    pub path: Option<String>,
}

#[tauri::command]
pub async fn speak_text(_app: AppHandle, text: String, lang: String) -> Result<SpeakResult, String> {
    let content = text.trim().to_string();
    if content.is_empty() {
        return Ok(SpeakResult {
            engine: "edge".into(),
            path: None,
        });
    }

    // 先试 Edge 在线合成。
    let target = std::env::temp_dir().join(format!(
        "nibchat-tts-{}.mp3",
        uuid::Uuid::new_v4().simple()
    ));
    match super::edge_tts::synthesize(&content, &lang, &target).await {
        Ok(()) => {
            return Ok(SpeakResult {
                engine: "edge".into(),
                path: Some(target.to_string_lossy().to_string()),
            });
        }
        Err(reason) => {
            eprintln!("[speech] Edge 合成失败，回退系统语音：{reason}");
            let _ = std::fs::remove_file(&target);
        }
    }

    // 回退：系统 SAPI 语音。
    #[cfg(windows)]
    {
        tauri::async_runtime::spawn_blocking(move || say_sapi(&content, &lang))
            .await
            .map_err(|error| error.to_string())??;
        Ok(SpeakResult {
            engine: "sapi".into(),
            path: None,
        })
    }

    #[cfg(not(windows))]
    {
        Err("朗读失败：在线语音不可用，当前平台也没有系统语音".into())
    }
}

#[cfg(windows)]
fn say_sapi(text: &str, lang: &str) -> Result<(), String> {
    let prefix = lang
        .split(['-', '_'])
        .next()
        .unwrap_or(lang)
        .to_lowercase()
        .replace('\'', "");

    let script = format!(
        "Add-Type -AssemblyName System.Speech | Out-Null; \
         $s = New-Object System.Speech.Synthesis.SpeechSynthesizer; \
         $v = $s.GetInstalledVoices() | Where-Object {{ $_.Enabled -and $_.VoiceInfo.Culture.Name -like '{prefix}*' }} | Select-Object -First 1; \
         if ($v) {{ $s.SelectVoice($v.VoiceInfo.Name) }}; \
         $s.Speak($env:NIBCHAT_SPEAK_TEXT); \
         $s.Dispose()"
    );

    let mut command = std::process::Command::new("powershell");
    command
        .args(["-NoProfile", "-NonInteractive", "-Command", &script])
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
