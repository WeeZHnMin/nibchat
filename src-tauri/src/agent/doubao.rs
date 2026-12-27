pub mod body;
pub mod client;
pub mod filter;
pub mod identity;
pub mod memory;
pub mod mssdk;
pub mod risk;
pub mod sign;
pub mod sse;
pub mod tools;
pub mod turn;
pub mod upload;
pub mod util;
pub mod work;

use serde::Serialize;
use std::process::Stdio;
use tauri::{AppHandle, Manager};

pub const IDENTITY_FILE: &str = "doubao_identity.json";

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LoginState {
    pub logged_in: bool,

    pub user_id: String,

    pub nickname: String,

    pub identity_path: String,

    #[serde(skip_serializing_if = "Option::is_none")]
    pub verified: Option<bool>,

    #[serde(skip_serializing_if = "Option::is_none")]
    pub problem: Option<String>,

    #[serde(skip_serializing_if = "Option::is_none")]
    pub expires_at: Option<u64>,
}

enum NicknameCheck {
    Found(String),
    Missing,
    Unreachable(String),
}

const SCRIPT: &str = "doubao-login.mjs";

fn identity_path(app: &AppHandle) -> Result<std::path::PathBuf, String> {
    crate::app::paths::config_dir(app).map(|dir| dir.join(IDENTITY_FILE))
}

/// 登录脚本的位置。
///
/// 打包时 `../scripts/doubao-login.mjs` 会被 Tauri 存成 `_up_/scripts/...`
/// （`..` 变成 `_up_`），光看 exe 同级的 `scripts/` 永远找不到。
fn script_path(app: &AppHandle) -> Result<std::path::PathBuf, String> {
    use tauri::Manager;

    let mut candidates: Vec<std::path::PathBuf> = Vec::new();
    if let Ok(dir) = app.path().resource_dir() {
        candidates.push(dir.join("_up_").join("scripts").join(SCRIPT));
        candidates.push(dir.join("scripts").join(SCRIPT));
        candidates.push(dir.join(SCRIPT));
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            candidates.push(dir.join("_up_").join("scripts").join(SCRIPT));
            candidates.push(dir.join("scripts").join(SCRIPT));
            candidates.push(dir.join(SCRIPT));
        }
    }
    if let Some(manifest) = option_env!("CARGO_MANIFEST_DIR") {
        candidates.push(std::path::Path::new(manifest).join("..").join("scripts").join(SCRIPT));
    }
    candidates
        .into_iter()
        .find(|path| path.is_file())
        .ok_or_else(|| "找不到豆包登录脚本 scripts/doubao-login.mjs".to_string())
}

fn read_identity(path: &std::path::Path) -> Option<serde_json::Value> {
    crate::app::paths::read_json::<serde_json::Value>(path)
}

fn has_session_cookie(identity: &serde_json::Value) -> bool {
    identity
        .get("cookies")
        .and_then(|cookies| cookies.as_object())
        .map(|cookies| {
            ["sessionid", "sessionid_ss"].iter().any(|name| {
                cookies
                    .get(*name)
                    .and_then(serde_json::Value::as_str)
                    .is_some_and(|value| !value.trim().is_empty())
            })
        })
        .unwrap_or(false)
}

fn sid_guard_expires(identity: &serde_json::Value) -> Option<u64> {
    let raw = identity
        .get("cookies")
        .and_then(|cookies| cookies.get("sid_guard"))
        .and_then(serde_json::Value::as_str)?;
    let decoded = percent_decode(raw.trim());
    let mut parts = decoded.split('|');
    let _hash = parts.next()?;
    let issued = parts.next()?.trim().parse::<u64>().ok()?;
    let max_age = parts.next()?.trim().parse::<u64>().ok()?;
    if issued == 0 || max_age == 0 {
        return None;
    }
    Some(issued.saturating_add(max_age))
}

fn percent_decode(value: &str) -> String {
    let bytes = value.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' && index + 2 < bytes.len() {
            let hex = &value[index + 1..index + 3];
            if let Ok(byte) = u8::from_str_radix(hex, 16) {
                out.push(byte);
                index += 3;
                continue;
            }
        }
        out.push(bytes[index]);
        index += 1;
    }
    String::from_utf8_lossy(&out).to_string()
}

pub(crate) fn extract_router_data(html: &str) -> Option<serde_json::Value> {
    const MARKER: &str = "window._ROUTER_DATA = ";
    let start = html.find(MARKER)? + MARKER.len();
    let mut stream = serde_json::Deserializer::from_str(&html[start..]).into_iter::<serde_json::Value>();
    stream.next()?.ok()
}

fn router_str<'a>(value: &'a serde_json::Value, path: &[&str]) -> Option<&'a str> {
    let mut node = value;
    for key in path {
        node = node.get(*key)?;
    }
    node.as_str()
}

async fn fetch_nickname(identity: &mut self::identity::Identity) -> NicknameCheck {
    let cookie_header = identity.cookie_header();
    if cookie_header.is_empty() {
        return NicknameCheck::Missing;
    }
    let user_agent = identity.user_agent();
    let user_agent = if user_agent.is_empty() {
        "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 \
         (KHTML, like Gecko) Chrome/151.0.0.0 Safari/537.36"
    } else {
        user_agent.as_str()
    };

    crate::agent::doubao::util::install_crypto_provider();
    let Ok(client) = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(15))
        .build()
    else {
        return NicknameCheck::Unreachable("初始化 HTTP 客户端失败".into());
    };
    let response = match client
        .get("https://www.doubao.com/chat")
        .header(reqwest::header::COOKIE, cookie_header)
        .header(reqwest::header::USER_AGENT, user_agent)
        .header(reqwest::header::ACCEPT_LANGUAGE, "zh-CN,zh;q=0.9")
        .send()
        .await
    {
        Ok(response) => response,
        Err(error) => return NicknameCheck::Unreachable(error.to_string()),
    };
    let set_cookies: Vec<String> = response
        .headers()
        .get_all(reqwest::header::SET_COOKIE)
        .iter()
        .filter_map(|value| value.to_str().ok().map(str::to_string))
        .collect();
    if !set_cookies.is_empty() {
        if let Err(error) = identity.merge_set_cookies(&set_cookies) {
            eprintln!("[doubao] 保存账号检查返回的 Cookie 失败：{error}");
        }
    }
    if !response.status().is_success() {
        if matches!(response.status().as_u16(), 401 | 403) {
            return NicknameCheck::Missing;
        }
        return NicknameCheck::Unreachable(format!("豆包网页返回 HTTP {}", response.status()));
    }
    let html = match response.text().await {
        Ok(html) => html,
        Err(error) => return NicknameCheck::Unreachable(error.to_string()),
    };
    let Some(data) = extract_router_data(&html) else {
        return NicknameCheck::Missing;
    };
    let name = router_str(
        &data,
        &[
            "loaderData",
            "chat_layout",
            "chat_layout",
            "accountInfo",
            "data",
            "screen_name",
        ],
    )
    .filter(|name| !name.trim().is_empty())
    .map(str::to_string);
    match name {
        Some(name) => NicknameCheck::Found(name),
        None => NicknameCheck::Missing,
    }
}

#[tauri::command]
pub async fn doubao_account(app: AppHandle) -> Result<LoginState, String> {
    let state = doubao_login_state(app.clone())?;
    if !state.logged_in {
        return Ok(state);
    }
    let path = identity_path(&app)?;
    let Ok(mut identity) = self::identity::Identity::load(&path) else {
        return Ok(state);
    };
    let mut next = state;
    match fetch_nickname(&mut identity).await {
        NicknameCheck::Found(name) => {
            next.nickname = name;
            next.verified = Some(true);
            next.problem = None;
        }
        NicknameCheck::Missing => {
            next.nickname.clear();
            next.verified = Some(false);
            next.problem = Some("豆包没有返回账号信息，登录态可能已失效，请重新登录".into());
        }
        NicknameCheck::Unreachable(reason) => {
            next.verified = None;
            next.problem = Some(format!("无法连接豆包确认登录态：{reason}"));
        }
    }
    Ok(next)
}

#[tauri::command]
pub fn doubao_login_state(app: AppHandle) -> Result<LoginState, String> {
    let path = identity_path(&app)?;
    let display = path.display().to_string();
    let Some(identity) = read_identity(&path) else {
        return Ok(LoginState {
            logged_in: false,
            user_id: String::new(),
            nickname: String::new(),
            identity_path: display,
            verified: Some(false),
            problem: None,
            expires_at: None,
        });
    };
    let has_cookie = has_session_cookie(&identity);
    let expires_at = sid_guard_expires(&identity);
    let expired = expires_at.is_some_and(|expires| expires <= crate::agent::doubao::util::now_sec());
    let logged_in = has_cookie && !expired;
    let user_id = identity
        .get("user")
        .and_then(|user| user.get("doubao_uid"))
        .and_then(|uid| uid.as_str())
        .unwrap_or("")
        .to_string();
    Ok(LoginState {
        logged_in,
        user_id,
        nickname: String::new(),
        identity_path: display,
        verified: None,
        problem: if has_cookie && expired {
            Some("豆包登录态已过期，请重新登录".into())
        } else {
            None
        },
        expires_at,
    })
}

#[tauri::command]
pub async fn doubao_login(app: AppHandle) -> Result<LoginState, String> {
    let script = script_path(&app)?;
    let target = identity_path(&app)?;
    if let Some(directory) = target.parent() {
        std::fs::create_dir_all(directory).map_err(|error| error.to_string())?;
    }

    let node = crate::app::paths::which_node()
        .ok_or_else(|| "未找到 Node.js，豆包登录需要它。请安装 Node 18 或更新版本。".to_string())?;

    let mut command = tokio::process::Command::new(node);
    command
        .arg(script)
        .arg("--out")
        .arg(&target)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(false);
    // 登录态在后台采集，别弹控制台窗口。
    #[cfg(windows)]
    {
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }

    let output = command
        .output()
        .await
        .map_err(|error| format!("启动登录脚本失败：{error}"))?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let stdout = String::from_utf8_lossy(&output.stdout);
        let detail = if !stderr.trim().is_empty() {
            stderr.trim()
        } else {
            stdout.trim()
        };
        return Err(if detail.is_empty() {
            "登录失败，未获得详细原因".into()
        } else {
            format!("登录失败：{detail}")
        });
    }

    doubao_login_state(app)
}

#[tauri::command]
pub fn doubao_logout(app: AppHandle) -> Result<LoginState, String> {
    let path = identity_path(&app)?;
    match std::fs::remove_file(&path) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(format!("删除登录态失败：{error}")),
    }
    app.state::<crate::app::storage::Storage>()
        .clear_provider_sessions("doubao")?;
    app.state::<crate::app::storage::Storage>()
        .clear_provider_sessions("doubao_work")?;
    Ok(LoginState {
        logged_in: false,
        user_id: String::new(),
        nickname: String::new(),
        identity_path: path.display().to_string(),
        verified: Some(false),
        problem: None,
        expires_at: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_session_cookie() {
        let with = serde_json::json!({ "cookies": { "sessionid": "x" } });
        assert!(has_session_cookie(&with));

        let alt = serde_json::json!({ "cookies": { "sessionid_ss": "x" } });
        assert!(has_session_cookie(&alt));

        let without = serde_json::json!({ "cookies": { "s_v_web_id": "x" } });
        assert!(!has_session_cookie(&without));

        let empty = serde_json::json!({});
        assert!(!has_session_cookie(&empty));

        let blank = serde_json::json!({ "cookies": { "sessionid": "  " } });
        assert!(!has_session_cookie(&blank));
    }

    #[test]
    fn sid_guard_expiry_is_parsed_and_zero_means_unknown() {
        let identity = serde_json::json!({
            "cookies": { "sid_guard": "abc%7C1798240349%7C2474583%7CSat%2C+23-Jan-2027" }
        });
        assert_eq!(sid_guard_expires(&identity), Some(1798240349 + 2474583));
        let missing = serde_json::json!({ "cookies": { "sessionid": "x" } });
        assert_eq!(sid_guard_expires(&missing), None);
        let zero = serde_json::json!({ "cookies": { "sid_guard": "a|0|0|x" } });
        assert_eq!(sid_guard_expires(&zero), None);
    }

    #[test]
    fn missing_identity_reads_as_logged_out() {
        let path = std::env::temp_dir().join("nibchat-no-such-identity.json");
        let _ = std::fs::remove_file(&path);
        assert!(read_identity(&path).is_none());
    }

    #[test]
    fn extracts_router_data_from_page_html() {
        let html = r#"<html><script>window._ROUTER_DATA = {"loaderData":{"chat_layout":{"chat_layout":{"accountInfo":{"data":{"screen_name":"Hhh"}}}}}};</script></html>"#;
        let data = extract_router_data(html).expect("应能解析");
        assert_eq!(
            router_str(
                &data,
                &["loaderData", "chat_layout", "chat_layout", "accountInfo", "data", "screen_name"]
            ),
            Some("Hhh")
        );
    }

    #[test]
    fn router_data_survives_braces_inside_strings() {
        let html = r#"window._ROUTER_DATA = {"a":"含{花括号}的文本","b":{"c":1}};"#;
        let data = extract_router_data(html).expect("应能解析");
        assert_eq!(data["a"], "含{花括号}的文本");
        assert_eq!(data["b"]["c"], 1);
    }

    #[test]
    fn missing_router_data_is_none() {
        assert!(extract_router_data("<html>没有数据</html>").is_none());
    }
}
