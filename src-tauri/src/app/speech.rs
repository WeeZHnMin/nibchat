//! 用系统语音包朗读文本。
//!
//! WebView2 里的 `speechSynthesis` 在这个项目上拿不到任何声音——
//! `getVoices()` 返回空数组，Chromium 那套 TTS 通道和 Windows 自己的
//! 语音包是两回事。所以改走 SAPI（`tts` crate 就是对它的封装），
//! 系统装了什么语音就用什么。

use tauri::AppHandle;

/// 按语言前缀挑一个系统语音，挑不到就用默认的。
#[cfg(windows)]
fn pick_voice(engine: &mut tts::Tts, lang: &str) -> Option<()> {
    let want = lang.split(['-', '_']).next().unwrap_or(lang).to_lowercase();
    if want.is_empty() {
        return None;
    }
    let voices = engine.voices().ok()?;
    let voice = voices
        .into_iter()
        .find(|item| item.language().to_lowercase().starts_with(&want))?;
    engine.set_voice(&voice).ok()?;
    Some(())
}

#[cfg(not(windows))]
fn pick_voice(_engine: &mut (), _lang: &str) -> Option<()> {
    None
}

#[tauri::command]
pub async fn speak_text(_app: AppHandle, text: String, lang: String) -> Result<(), String> {
    let content = text.trim().to_string();
    if content.is_empty() {
        return Ok(());
    }

    #[cfg(windows)]
    {
        // SAPI 的初始化和朗读都是阻塞的，放后台线程，别卡住 UI。
        tauri::async_runtime::spawn_blocking(move || {
            let mut engine = tts::Tts::default().map_err(|error| error.to_string())?;
            pick_voice(&mut engine, &lang);
            // false = 不打断正在读的内容。连点几次就是排队读，不会互相掐。
            engine
                .speak(content, false)
                .map(|_utterance| ())
                .map_err(|error| error.to_string())
        })
        .await
        .map_err(|error| error.to_string())?
    }

    #[cfg(not(windows))]
    {
        let _ = lang;
        Err("当前平台还没有接系统语音".into())
    }
}
