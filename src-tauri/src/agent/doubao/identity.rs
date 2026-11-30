use serde_json::Value;
use std::path::{Path, PathBuf};

pub const FILE_NAME: &str = "doubao_identity.json";

pub struct Identity {
    data: Value,
}

impl Identity {
    pub fn load(path: &Path) -> Result<Self, String> {
        let text = std::fs::read_to_string(path)
            .map_err(|error| format!("读取登录态失败：{error}"))?;
        let data: Value =
            serde_json::from_str(&text).map_err(|error| format!("登录态格式不对：{error}"))?;
        Ok(Self { data })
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
            .map(|map| map.contains_key("sessionid") || map.contains_key("sessionid_ss"))
            .unwrap_or(false)
    }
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
        };
        assert!(!id.is_logged_in());
    }
}
