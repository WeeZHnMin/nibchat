use serde::Serialize;
use serde_json::{json, Value};
use tauri::AppHandle;

use super::client::{Chat, BASE};
use super::identity::Identity;
use super::util::quote;

const WEB_QUERY_KEYS: [(&str, &str); 19] = [
    ("version_code", "version_code"),
    ("language", "language"),
    ("device_platform", "device_platform"),
    ("doubao_device_platform", "doubao_device_platform"),
    ("aid", "aid"),
    ("os", "os"),
    ("real_aid", "real_aid"),
    ("pkg_type", "pkg_type"),
    ("device_id", "device_id"),
    ("pc_version", "pc_version"),
    ("doubao_pc_version", "doubao_pc_version"),
    ("web_id", "web_id"),
    ("tea_uuid", "tea_uuid"),
    ("region", "region"),
    ("sys_region", "sys_region"),
    ("samantha_web", "samantha_web"),
    ("web_platform", "web_platform"),
    ("use-olympus-account", "use_olympus_account"),
    ("web_tab_id", "web_tab_id"),
];

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DoubaoMemory {
    pub id: String,
    pub content: String,
    pub date: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DoubaoMemoryState {
    pub logged_in: bool,
    pub switch_on: bool,
    pub available: bool,
    pub count: usize,
    pub limit: usize,
    pub memories: Vec<DoubaoMemory>,
}

impl DoubaoMemoryState {
    fn logged_out() -> Self {
        Self {
            logged_in: false,
            switch_on: false,
            available: false,
            count: 0,
            limit: 0,
            memories: Vec::new(),
        }
    }
}

fn common_query(identity: &Identity, ms_token: Option<&str>) -> String {
    let mut pairs: Vec<(String, String)> = WEB_QUERY_KEYS
        .iter()
        .map(|(key, device_key)| ((*key).to_string(), identity.device(device_key)))
        .collect();
    if let Some(token) = ms_token {
        pairs.push(("msToken".to_string(), token.to_string()));
    }
    let refs: Vec<(&str, &str)> = pairs
        .iter()
        .map(|(key, value)| (key.as_str(), value.as_str()))
        .collect();
    super::util::urlencode(&refs)
}

fn bot_list_payload(bot_id: &str) -> Value {
    json!({"bot_id_list": [bot_id], "scene": "default"})
}

fn delete_payload(bot_id: &str, id: &str) -> Value {
    json!({"bot_id": bot_id, "memory_ids": {"saved_memory": [id]}})
}

fn clear_payload(bot_id: &str) -> Value {
    json!({"bot_id": bot_id})
}

fn switch_payload(bot_id: &str, enabled: bool) -> Value {
    json!({"bot_id": bot_id, "bot_memory_switch_status": enabled})
}

fn parse_memories(response: &Value) -> Vec<DoubaoMemory> {
    response
        .pointer("/data/saved_memory")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(|item| {
                    let id = item.get("id")?.as_str()?.trim();
                    if id.is_empty() {
                        return None;
                    }
                    Some(DoubaoMemory {
                        id: id.to_string(),
                        content: item
                            .get("content")
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .to_string(),
                        date: item
                            .get("date")
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .to_string(),
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

fn response_error(value: &Value) -> Option<String> {
    let code = value.get("code").and_then(Value::as_i64)?;
    if code == 0 {
        return None;
    }
    let message = value
        .get("msg")
        .and_then(Value::as_str)
        .filter(|text| !text.trim().is_empty())
        .or_else(|| value.get("message").and_then(Value::as_str))
        .unwrap_or("未知错误");
    Some(format!("豆包返回错误（{code}）：{message}"))
}

async fn post_json(
    chat: &mut Chat,
    path: &str,
    payload: Value,
    signed: bool,
) -> Result<Value, String> {
    let body = serde_json::to_string(&payload).map_err(|error| error.to_string())?;
    let query = common_query(
        chat.identity(),
        if signed {
            Some(chat.ms_token_value())
        } else {
            None
        },
    );
    let url = if signed {
        let signature = chat.sign_query(&query, &body);
        format!("{BASE}{path}?{query}&a_bogus={}", quote(&signature))
    } else {
        format!("{BASE}{path}?{query}")
    };
    let cookie = chat.identity().cookie_header();
    if cookie.is_empty() {
        return Err("尚未登录豆包，请先登录".into());
    }
    let user_agent = chat.identity().user_agent();
    if user_agent.is_empty() {
        return Err("登录态里缺少 User-Agent，请重新登录豆包".into());
    }
    let http = chat.http_client().clone();
    let response = http
        .post(&url)
        .header(reqwest::header::CONTENT_TYPE, "application/json")
        .header(reqwest::header::USER_AGENT, user_agent)
        .header(reqwest::header::REFERER, format!("{BASE}/chat/"))
        .header(reqwest::header::ACCEPT, "application/json, text/plain, */*")
        .header(reqwest::header::ACCEPT_ENCODING, "identity")
        .header(reqwest::header::COOKIE, cookie)
        .body(body)
        .send()
        .await
        .map_err(|error| format!("请求豆包失败：{error}"))?;
    let set_cookies: Vec<String> = response
        .headers()
        .get_all(reqwest::header::SET_COOKIE)
        .iter()
        .filter_map(|value| value.to_str().ok().map(str::to_string))
        .collect();
    if !set_cookies.is_empty() {
        if let Err(error) = chat.identity_mut().merge_set_cookies(&set_cookies) {
            eprintln!("[doubao] 保存豆包记忆接口返回的 Cookie 失败：{error}");
        }
    }
    let status = response.status();
    let text = response
        .text()
        .await
        .map_err(|error| format!("读取豆包返回失败：{error}"))?;
    if !status.is_success() {
        let snippet: String = text.trim().chars().take(180).collect();
        if matches!(status.as_u16(), 401 | 403) {
            return Err("豆包登录态已失效，请重新登录".into());
        }
        return Err(format!("豆包返回 HTTP {}：{snippet}", status.as_u16()));
    }
    let value: Value = serde_json::from_str(&text).map_err(|_| {
        let snippet: String = text.trim().chars().take(120).collect();
        format!("豆包返回了无法解析的数据：{snippet}")
    })?;
    if let Some(error) = response_error(&value) {
        return Err(error);
    }
    Ok(value)
}

fn require_bot_id(chat: &Chat) -> Result<String, String> {
    let bot_id = chat.identity().bot_id();
    if bot_id.trim().is_empty() {
        return Err("登录态里缺少 bot_id，请重新登录豆包".into());
    }
    Ok(bot_id)
}

async fn open_chat(app: &AppHandle) -> Result<Chat, String> {
    let identity = Identity::load_from_app(app)?;
    if !identity.is_logged_in() {
        return Err("尚未登录豆包，请先登录".into());
    }
    let mut chat = Chat::open(identity)?;
    chat.ensure_fresh_token().await;
    Ok(chat)
}

async fn fetch_memories(chat: &mut Chat, bot_id: &str) -> Result<Vec<DoubaoMemory>, String> {
    let response = post_json(chat, "/chat/memory/list", clear_payload(bot_id), false).await?;
    Ok(parse_memories(&response))
}

async fn fetch_state(chat: &mut Chat) -> Result<DoubaoMemoryState, String> {
    let bot_id = require_bot_id(chat)?;
    let bot_response = post_json(
        chat,
        "/alice/bot/get_bot_list_v2",
        bot_list_payload(&bot_id),
        true,
    )
    .await?;
    let config = bot_response
        .pointer("/data/0/bot_memory_config")
        .ok_or("豆包没有返回记忆设置")?;
    let switch_on = config
        .get("switch_status")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let available = config
        .get("enable_bot_memory")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let limit = config
        .get("bot_memory_cnt_limit")
        .and_then(Value::as_u64)
        .unwrap_or(0) as usize;
    let memories = fetch_memories(chat, &bot_id).await?;
    Ok(DoubaoMemoryState {
        logged_in: true,
        switch_on,
        available,
        count: memories.len(),
        limit,
        memories,
    })
}

#[tauri::command]
pub async fn get_doubao_memory_state(app: AppHandle) -> Result<DoubaoMemoryState, String> {
    let Ok(identity) = Identity::load_from_app(&app) else {
        return Ok(DoubaoMemoryState::logged_out());
    };
    if !identity.is_logged_in() {
        return Ok(DoubaoMemoryState::logged_out());
    }
    let mut chat = Chat::open(identity)?;
    chat.ensure_fresh_token().await;
    fetch_state(&mut chat).await
}

#[tauri::command]
pub async fn set_doubao_memory_switch(
    app: AppHandle,
    enabled: bool,
) -> Result<DoubaoMemoryState, String> {
    let mut chat = open_chat(&app).await?;
    let bot_id = require_bot_id(&chat)?;
    post_json(
        &mut chat,
        "/alice/bot/update_bot",
        switch_payload(&bot_id, enabled),
        true,
    )
    .await?;
    fetch_state(&mut chat).await
}

#[tauri::command]
pub async fn delete_doubao_memory(
    app: AppHandle,
    id: String,
) -> Result<DoubaoMemoryState, String> {
    let id = id.trim();
    if id.is_empty() {
        return Err("缺少记忆 id".into());
    }
    let mut chat = open_chat(&app).await?;
    let bot_id = require_bot_id(&chat)?;
    post_json(
        &mut chat,
        "/chat/memory/delete",
        delete_payload(&bot_id, id),
        false,
    )
    .await?;
    fetch_state(&mut chat).await
}

#[tauri::command]
pub async fn clear_doubao_memories(app: AppHandle) -> Result<DoubaoMemoryState, String> {
    let mut chat = open_chat(&app).await?;
    let bot_id = require_bot_id(&chat)?;
    post_json(
        &mut chat,
        "/chat/memory/clear",
        clear_payload(&bot_id),
        false,
    )
    .await?;
    fetch_state(&mut chat).await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_identity() -> (std::path::PathBuf, Identity) {
        let dir = std::env::temp_dir().join(format!("nibchat-memory-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("doubao_identity.json");
        let data = json!({
            "cookies": {"sessionid": "abc"},
            "user": {"bot_id": "bot-1", "doubao_uid": "user-1"},
            "device": {
                "aid": 497858,
                "real_aid": 497858,
                "region": "CN",
                "sys_region": "CN",
                "language": "zh",
                "os": "windows",
                "device_platform": "web",
                "doubao_device_platform": "web",
                "web_platform": "browser",
                "pkg_type": "release_version",
                "samantha_web": 1,
                "use_olympus_account": 1,
                "version_code": 20800,
                "pc_version": "3.51.0",
                "doubao_pc_version": "3.51.0",
                "web_id": "w1",
                "tea_uuid": "w1",
                "device_id": 123,
                "web_tab_id": "tab-1",
                "user_agent": "UA/1.0"
            }
        });
        std::fs::write(&path, serde_json::to_vec(&data).unwrap()).unwrap();
        let identity = Identity::load(&path).unwrap();
        (dir, identity)
    }

    #[test]
    fn memory_query_matches_web_names_and_only_signs_with_token() {
        let (dir, identity) = temp_identity();
        let query = common_query(&identity, None);
        assert!(query.starts_with("version_code=20800&language=zh&device_platform=web"));
        assert!(query.contains("&use-olympus-account=1&web_tab_id=tab-1"));
        assert!(!query.contains("msToken="));
        let signed = common_query(&identity, Some("tok-1"));
        assert!(signed.ends_with("&msToken=tok-1"));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn payloads_match_the_web_client_shape() {
        assert_eq!(
            delete_payload("bot-1", "mem-1"),
            json!({"bot_id": "bot-1", "memory_ids": {"saved_memory": ["mem-1"]}})
        );
        assert_eq!(clear_payload("bot-1"), json!({"bot_id": "bot-1"}));
        assert_eq!(
            switch_payload("bot-1", false),
            json!({"bot_id": "bot-1", "bot_memory_switch_status": false})
        );
        assert_eq!(
            bot_list_payload("bot-1"),
            json!({"bot_id_list": ["bot-1"], "scene": "default"})
        );
    }

    #[test]
    fn memory_list_parses_without_requiring_optional_fields() {
        let response = json!({
            "code": 0,
            "data": {
                "agent_soul": [],
                "saved_memory": [
                    {"id": "mem-1", "content": "喜欢简洁回答", "date": "2026/11/25"},
                    {"id": "mem-2", "content": "第二行\n内容"},
                    {"id": "", "content": "应忽略"},
                    {"content": "缺 id"}
                ]
            }
        });
        let memories = parse_memories(&response);
        assert_eq!(memories.len(), 2);
        assert_eq!(memories[0].id, "mem-1");
        assert_eq!(memories[0].date, "2026/11/25");
        assert_eq!(memories[1].content, "第二行\n内容");
        assert!(memories[1].date.is_empty());
        assert!(parse_memories(&json!({"data": {}})).is_empty());
    }

    #[test]
    fn non_zero_business_code_is_an_error() {
        let value = json!({"code": -7, "msg": "login required"});
        assert_eq!(
            response_error(&value).as_deref(),
            Some("豆包返回错误（-7）：login required")
        );
        assert!(response_error(&json!({"code": 0, "msg": ""})).is_none());
        assert!(response_error(&json!({"data": {}})).is_none());
    }
}
