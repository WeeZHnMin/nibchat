//! 用系统语音包朗读文本。
//!
//! 不能用 WebView2 的 `speechSynthesis`（这台机器上 `getVoices()` 是空数组），
//! 也不用 `tts` crate（它只枚举到三个中文语音，看不见 Zira）。两者都不是
//! 「系统语音包」，只有 PowerShell 的 `System.Speech` 能看到全部。
//!
//! 用户文本走环境变量传，不拼进命令行，免得引号把脚本截断。

use tauri::AppHandle;

#[cfg(windows)]
fn say(text: &str, lang: &str) -> Result<(), String> {
    // 按语言前缀挑语音；挑不到就让系统用默认的。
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

    #[cfg(windows)]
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

#[tauri::command]
pub async fn speak_text(_app: AppHandle, text: String, lang: String) -> Result<(), String> {
    let content = text.trim().to_string();
    if content.is_empty() {
        return Ok(());
    }

    #[cfg(windows)]
    {
        // PowerShell 启动 + 朗读都是阻塞的，放后台线程，别卡住 UI。
        tauri::async_runtime::spawn_blocking(move || say(&content, &lang))
            .await
            .map_err(|error| error.to_string())?
    }

    #[cfg(not(windows))]
    {
        let _ = lang;
        Err("当前平台还没有接系统语音".into())
    }
}
