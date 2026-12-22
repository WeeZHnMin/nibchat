use serde_json::Value;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

pub const FILE_NAME: &str = "doubao_identity.json";
static FILE_LOCK: Mutex<()> = Mutex::new(());

pub struct Identity {
    data: Value,
    path: Option<PathBuf>,
}

impl Identity {
    pub fn load(path: &Path) -> Result<Self, String> {
        let text = std::fs::read_to_string(path)
            .map_err(|error| format!("读取登录态失败：{error}"))?;
        let data: Value =
            serde_json::from_str(&text).map_err(|error| format!("登录态格式不对：{error}"))?;
        Ok(Self {
            data,
            path: Some(path.to_path_buf()),
        })
    }

    pub fn load_from_app(app: &tauri::AppHandle) -> Result<Self, String> {
        let path = crate::app::paths::config_dir(app)?.join(FILE_NAME);
        Self::load(&path)
    }

    #[allow(dead_code)]
    pub fn path_in(app: &tauri::AppHandle) -> Result<PathBuf, String> {
        Ok(crate::app::paths::config_dir(app)?.join(FILE_NAME))
    }

    pub fn bot_id(&self) -> String {
        self.data["user"]["bot_id"].as_str().unwrap_or("").to_string()
    }

    /// `doubao_uid`。TOS 上传的 `x-storage-u` 头要的就是它。
    pub fn user_id(&self) -> String {
        self.data["user"]["doubao_uid"]
            .as_str()
            .unwrap_or("")
            .to_string()
    }

    pub fn user_agent(&self) -> String {
        self.data["device"]["user_agent"]
            .as_str()
            .unwrap_or("")
            .to_string()
    }

    pub fn ms_token(&self) -> String {
        self.data["xmst"]
            .as_str()
            .or_else(|| self.data["captured"]["msToken"].as_str())
            .unwrap_or("")
            .to_string()
    }

    pub fn ms_token_refreshed_at(&self) -> Option<u64> {
        self.data["captured"]["msTokenRefreshedAt"].as_u64()
    }

    pub fn save_ms_token(&mut self, token: &str) -> Result<(), String> {
        let now = crate::agent::doubao::util::now_ms();
        apply_ms_token(&mut self.data, token, now)?;
        let Some(path) = &self.path else {
            return Ok(());
        };
        let _guard = file_lock();
        let mut disk = read_identity(path).unwrap_or_else(|| self.data.clone());
        apply_ms_token(&mut disk, token, now)?;
        write_identity(path, &disk)?;
        self.data = disk;
        Ok(())
    }

    pub fn merge_set_cookies(&mut self, headers: &[String]) -> Result<bool, String> {
        if !apply_set_cookies(&mut self.data, headers) {
            return Ok(false);
        }
        let Some(path) = &self.path else {
            return Ok(true);
        };
        let _guard = file_lock();
        let mut disk = read_identity(path).unwrap_or_else(|| self.data.clone());
        if apply_set_cookies(&mut disk, headers) {
            write_identity(path, &disk)?;
        }
        self.data = disk;
        Ok(true)
    }

    pub fn cookie_header(&self) -> String {
        self.data["cookies"]
            .as_object()
            .map(|map| {
                map.iter()
                    .filter_map(|(k, v)| v.as_str().map(|v| format!("{k}={v}")))
                    .collect::<Vec<_>>()
                    .join("; ")
            })
            .unwrap_or_default()
    }

    pub fn device(&self, key: &str) -> String {
        match &self.data["device"][key] {
            Value::String(text) => text.clone(),
            Value::Number(number) => number.to_string(),
            Value::Bool(flag) => flag.to_string(),
            _ => String::new(),
        }
    }

    /// 21 个设备参数 + msToken 的 query 串。
    ///
    /// 抽出来是因为 `a_bogus` 签名覆盖这整串：对话（client.rs）和上传（upload.rs）
    /// 必须逐字节一致，否则同一个 identity 会算出两种签名，其中一种必然被拒。
    pub fn query_string(&self, ms_token: &str) -> String {
        let mut pairs: Vec<(String, String)> = QUERY_KEYS
            .iter()
            .map(|key| ((*key).to_string(), self.device(key)))
            .collect();
        pairs.push(("msToken".to_string(), ms_token.to_string()));
        let refs: Vec<(&str, &str)> = pairs
            .iter()
            .map(|(key, value)| (key.as_str(), value.as_str()))
            .collect();
        crate::agent::doubao::util::urlencode(&refs)
    }

    pub fn fingerprint(&self) -> Option<&Value> {
        self.data.get("fingerprint").filter(|v| v.is_object())
    }

    pub fn is_logged_in(&self) -> bool {
        self.data["cookies"]
            .as_object()
            .map(|map| {
                ["sessionid", "sessionid_ss"].iter().any(|name| {
                    map.get(*name)
                        .and_then(Value::as_str)
                        .is_some_and(|value| !value.trim().is_empty())
                })
            })
            .unwrap_or(false)
    }
}

fn file_lock() -> std::sync::MutexGuard<'static, ()> {
    FILE_LOCK.lock().unwrap_or_else(|error| error.into_inner())
}

fn read_identity(path: &Path) -> Option<Value> {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
}

fn write_identity(path: &Path, data: &Value) -> Result<(), String> {
    if let Some(directory) = path.parent() {
        std::fs::create_dir_all(directory).map_err(|error| error.to_string())?;
    }
    let mut bytes = serde_json::to_vec_pretty(data).map_err(|error| error.to_string())?;
    bytes.push(b'\n');
    let temporary = path.with_extension("json.tmp");
    std::fs::write(&temporary, bytes).map_err(|error| error.to_string())?;
    if let Err(error) = std::fs::rename(&temporary, path) {
        let _ = std::fs::remove_file(&temporary);
        return Err(format!("保存登录态失败：{error}"));
    }
    Ok(())
}

fn apply_ms_token(data: &mut Value, token: &str, now: u64) -> Result<(), String> {
    let Some(root) = data.as_object_mut() else {
        return Err("登录态格式不对".into());
    };
    root.insert("xmst".into(), Value::String(token.to_string()));
    let captured = root
        .entry("captured")
        .or_insert_with(|| Value::Object(serde_json::Map::new()));
    if !captured.is_object() {
        *captured = Value::Object(serde_json::Map::new());
    }
    if let Some(captured) = captured.as_object_mut() {
        captured.insert("msToken".into(), Value::String(token.to_string()));
        captured.insert("msTokenRefreshedAt".into(), Value::from(now));
    }
    Ok(())
}

fn parse_set_cookie(header: &str) -> Option<(String, String, bool)> {
    let mut parts = header.split(';');
    let pair = parts.next()?.trim();
    let (name, value) = pair.split_once('=')?;
    let name = name.trim();
    if name.is_empty() {
        return None;
    }
    let value = value.trim();
    let mut remove = value.is_empty();
    for attribute in parts {
        let Some((key, raw)) = attribute.trim().split_once('=') else {
            continue;
        };
        if key.trim().eq_ignore_ascii_case("max-age") {
            if let Ok(seconds) = raw.trim().parse::<i64>() {
                if seconds <= 0 {
                    remove = true;
                }
            }
        }
    }
    Some((name.to_string(), value.to_string(), remove))
}

fn apply_set_cookies(data: &mut Value, headers: &[String]) -> bool {
    let mut changed = false;
    for header in headers {
        let Some((name, value, remove)) = parse_set_cookie(header) else {
            continue;
        };
        let Some(root) = data.as_object_mut() else {
            return changed;
        };
        let cookies = root
            .entry("cookies")
            .or_insert_with(|| Value::Object(serde_json::Map::new()));
        if !cookies.is_object() {
            *cookies = Value::Object(serde_json::Map::new());
        }
        if let Some(cookies) = cookies.as_object_mut() {
            if remove {
                changed |= cookies.remove(&name).is_some();
            } else if cookies.get(&name).and_then(Value::as_str) != Some(value.as_str()) {
                cookies.insert(name.clone(), Value::String(value.clone()));
                changed = true;
            }
        }
        if let Some(details) = root
            .get_mut("cookie_details")
            .and_then(Value::as_object_mut)
        {
            if remove {
                changed |= details.remove(&name).is_some();
            } else if let Some(detail) = details.get_mut(&name).and_then(Value::as_object_mut) {
                if detail.get("value").and_then(Value::as_str) != Some(value.as_str()) {
                    detail.insert("value".into(), Value::String(value));
                    changed = true;
                }
            }
        }
    }
    changed
}

pub const QUERY_KEYS: [&str; 21] = [
    "aid",
    "device_id",
    "device_platform",
    "doubao_device_platform",
    "doubao_pc_version",
    "fp",
    "language",
    "os",
    "pc_version",
    "pkg_type",
    "real_aid",
    "region",
    "samantha_web",
    "sys_region",
    "tea_uuid",
    "tz_name",
    "use_olympus_account",
    "version_code",
    "web_id",
    "web_platform",
    "web_tab_id",
];

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Identity {
        Identity {
            data: serde_json::json!({
                "cookies": {"sessionid": "abc", "s_v_web_id": "fp1"},
                "device": {
                    "aid": "497858",
                    "user_agent": "UA/1.0",
                    "web_id": "w1",
                    "version_code": 20800
                },
                "user": {"bot_id": "7338286299411103781", "doubao_uid": "u-1"},
                "xmst": "token-123",
                "fingerprint": {"nWID": {}, "wID": {}}
            }),
            path: None,
        }
    }

    #[test]
    fn reads_fields() {
        let id = sample();
        assert_eq!(id.bot_id(), "7338286299411103781");
        assert_eq!(id.user_id(), "u-1");
        assert_eq!(id.user_agent(), "UA/1.0");
        assert_eq!(id.ms_token(), "token-123");
        assert_eq!(id.device("aid"), "497858");
        assert!(id.is_logged_in());
        assert!(id.fingerprint().is_some());
    }

    #[test]
    fn cookie_header_joins_pairs() {
        let header = sample().cookie_header();
        assert!(header.contains("sessionid=abc"));
        assert!(header.contains("; "));
    }

    #[test]
    fn numeric_device_values_become_strings() {
        assert_eq!(sample().device("version_code"), "20800");
    }

    #[test]
    fn missing_cookie_means_logged_out() {
        let id = Identity {
            data: serde_json::json!({"cookies": {"s_v_web_id": "x"}}),
            path: None,
        };
        assert!(!id.is_logged_in());
        let blank = Identity {
            data: serde_json::json!({"cookies": {"sessionid": "  "}}),
            path: None,
        };
        assert!(!blank.is_logged_in());
    }

    #[test]
    fn refreshed_token_is_persisted_atomically() {
        let dir = std::env::temp_dir().join(format!("nibchat-identity-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("doubao_identity.json");
        let original = serde_json::json!({
            "cookies": {"sessionid": "abc"},
            "xmst": "old-token",
            "captured": {"msToken": "old-token", "note": "keep"}
        });
        std::fs::write(&path, serde_json::to_vec_pretty(&original).unwrap()).unwrap();

        let mut identity = Identity::load(&path).unwrap();
        assert_eq!(identity.ms_token_refreshed_at(), None);
        identity.save_ms_token("new-token").unwrap();
        assert_eq!(identity.ms_token(), "new-token");
        assert!(identity.ms_token_refreshed_at().is_some());

        let saved: Value =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(saved["xmst"], "new-token");
        assert_eq!(saved["captured"]["msToken"], "new-token");
        assert_eq!(saved["captured"]["note"], "keep");
        assert_eq!(saved["cookies"]["sessionid"], "abc");
        assert!(saved["captured"]["msTokenRefreshedAt"].as_u64().is_some());
        assert!(!path.with_extension("json.tmp").exists());

        identity.save_ms_token("newer-token").unwrap();
        assert_eq!(Identity::load(&path).unwrap().ms_token(), "newer-token");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn parses_set_cookie_values_and_deletions() {
        assert_eq!(
            parse_set_cookie("ttwid=abc=def; Path=/; HttpOnly"),
            Some(("ttwid".into(), "abc=def".into(), false))
        );
        assert_eq!(
            parse_set_cookie("hook_slardar_session_id=; Max-Age=0; Path=/"),
            Some(("hook_slardar_session_id".into(), "".into(), true))
        );
        assert_eq!(parse_set_cookie("novalue"), None);
        assert_eq!(parse_set_cookie("=bad"), None);
    }

    #[test]
    fn rotated_cookies_are_merged_and_persisted() {
        let dir = std::env::temp_dir().join(format!("nibchat-cookies-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("doubao_identity.json");
        let original = serde_json::json!({
            "cookies": {"sessionid": "abc", "ttwid": "old", "hook_slardar_session_id": "old", "gone": "bye"},
            "cookie_details": {
                "ttwid": {"value": "old"},
                "hook_slardar_session_id": {"value": "old"},
                "gone": {"value": "bye"}
            },
            "xmst": "keep-token",
            "captured": {"msToken": "keep-token"}
        });
        std::fs::write(&path, serde_json::to_vec_pretty(&original).unwrap()).unwrap();
        let headers: Vec<String> = [
            "ttwid=new; Path=/; Domain=.doubao.com; HttpOnly; Secure; SameSite=None",
            "hook_slardar_session_id=rotated; Max-Age=3600; Path=/",
            "gone=; Max-Age=0; Path=/",
            "garbage",
        ]
        .into_iter()
        .map(String::from)
        .collect();

        let mut identity = Identity::load(&path).unwrap();
        assert!(identity.merge_set_cookies(&headers).unwrap());
        let saved: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(saved["cookies"]["ttwid"], "new");
        assert_eq!(saved["cookies"]["hook_slardar_session_id"], "rotated");
        assert_eq!(saved["cookies"]["sessionid"], "abc");
        assert!(saved["cookies"].get("gone").is_none());
        assert_eq!(saved["cookie_details"]["ttwid"]["value"], "new");
        assert!(saved["cookie_details"].get("gone").is_none());
        assert_eq!(saved["xmst"], "keep-token");
        assert!(!identity.merge_set_cookies(&headers).unwrap());

        identity.save_ms_token("new-token").unwrap();
        let saved: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(saved["xmst"], "new-token");
        assert_eq!(saved["cookies"]["ttwid"], "new");
        assert_eq!(saved["cookies"]["hook_slardar_session_id"], "rotated");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
