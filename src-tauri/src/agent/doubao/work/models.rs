use std::sync::{Mutex, OnceLock};

use serde::Serialize;
use serde_json::{json, Value};

use super::super::client::{Chat, BASE};

static CACHE: OnceLock<Mutex<Option<WorkModels>>> = OnceLock::new();

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkReasoningOption {
    pub level: i64,
    pub name: String,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkModel {
    pub key: String,
    pub name: String,
    pub tag: String,
    pub default_reasoning: i64,
    pub reasoning_options: Vec<WorkReasoningOption>,
    pub extra_params: Value,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkModels {
    pub default_key: String,
    pub models: Vec<WorkModel>,
}

fn model_list(data: &Value) -> Option<&Vec<Value>> {
    if let Some(list) = data
        .pointer(
            "/loaderData/chat_layout/chat_layout/actionBarBriefList/modeSelectData/modeSelectConfig/menu_item_list",
        )
        .and_then(Value::as_array)
    {
        return Some(list);
    }
    fn walk(value: &Value) -> Option<&Vec<Value>> {
        match value {
            Value::Array(items) => {
                if items
                    .iter()
                    .any(|item| item.get("reasoning_effort_config").is_some())
                {
                    return Some(items);
                }
                items.iter().find_map(walk)
            }
            Value::Object(map) => map.values().find_map(walk),
            _ => None,
        }
    }
    walk(data)
}

fn default_key(data: &Value) -> Option<String> {
    let key = data.pointer(
        "/loaderData/chat_layout/chat_layout/actionBarBriefList/modeSelectData/modeSelectConfig/default_select_model_map/office/model_item_key",
    )?;
    key.as_str()
        .map(str::to_string)
        .or_else(|| key.as_i64().map(|value| value.to_string()))
}

pub fn parse_models(data: &Value) -> Result<WorkModels, String> {
    let list = model_list(data).ok_or("豆包页面里没有找到云电脑模型列表")?;
    let mut models = Vec::new();
    for item in list {
        let is_work = item
            .get("conversation_mode_list")
            .and_then(Value::as_array)
            .map(|modes| modes.iter().any(|mode| mode.as_str() == Some("office")))
            .unwrap_or(false);
        if !is_work {
            continue;
        }
        let Some(key) = item
            .get("model_item_key")
            .and_then(|value| {
                value
                    .as_str()
                    .map(str::to_string)
                    .or_else(|| value.as_i64().map(|number| number.to_string()))
            })
            .filter(|value| !value.is_empty())
        else {
            continue;
        };
        let name = item
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or(&key)
            .to_string();
        let tag = item
            .pointer("/tag_list/0/text")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let config = item.get("reasoning_effort_config");
        let default_reasoning = config
            .and_then(|value| value.get("default_level"))
            .and_then(Value::as_i64)
            .unwrap_or(5);
        let mut reasoning_options: Vec<WorkReasoningOption> = config
            .and_then(|value| value.get("option_list"))
            .and_then(Value::as_array)
            .map(|options| {
                options
                    .iter()
                    .filter_map(|option| {
                        Some(WorkReasoningOption {
                            level: option.get("level")?.as_i64()?,
                            name: option.get("name")?.as_str()?.to_string(),
                        })
                    })
                    .collect()
            })
            .unwrap_or_default();
        if reasoning_options.is_empty() {
            reasoning_options.push(WorkReasoningOption {
                level: default_reasoning,
                name: "自动".into(),
            });
        }
        let extra_params = item
            .get("model_extra_params")
            .filter(|value| value.is_object())
            .cloned()
            .unwrap_or_else(|| json!({}));
        models.push(WorkModel {
            key,
            name,
            tag,
            default_reasoning,
            reasoning_options,
            extra_params,
        });
    }
    if models.is_empty() {
        return Err("豆包页面里没有可用的云电脑模型".into());
    }
    let default_key = default_key(data)
        .filter(|key| models.iter().any(|model| &model.key == key))
        .unwrap_or_else(|| models[0].key.clone());
    Ok(WorkModels {
        default_key,
        models,
    })
}

async fn fetch_models(chat: &mut Chat) -> Result<WorkModels, String> {
    let http = chat.http_client().clone();
    let cookie = chat.identity().cookie_header();
    let user_agent = chat.identity().user_agent();
    if cookie.is_empty() || user_agent.is_empty() {
        return Err("豆包登录态不完整，请重新登录".into());
    }
    let response = http
        .get(format!("{BASE}/chat"))
        .header(reqwest::header::COOKIE, cookie)
        .header(reqwest::header::USER_AGENT, user_agent)
        .header(
            reqwest::header::ACCEPT,
            "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8",
        )
        .header(reqwest::header::ACCEPT_LANGUAGE, "zh-CN,zh;q=0.9")
        .header(reqwest::header::ACCEPT_ENCODING, "identity")
        .timeout(std::time::Duration::from_secs(20))
        .send()
        .await
        .map_err(|error| format!("获取云电脑模型列表失败：{error}"))?;
    let set_cookies: Vec<String> = response
        .headers()
        .get_all(reqwest::header::SET_COOKIE)
        .iter()
        .filter_map(|value| value.to_str().ok().map(str::to_string))
        .collect();
    if !set_cookies.is_empty() {
        if let Err(error) = chat.identity_mut().merge_set_cookies(&set_cookies) {
            eprintln!("[doubao-work] 保存模型列表接口返回的 Cookie 失败：{error}");
        }
    }
    let status = response.status();
    if !status.is_success() {
        if matches!(status.as_u16(), 401 | 403) {
            return Err("豆包登录态已失效，请重新登录".into());
        }
        return Err(format!("获取云电脑模型列表失败：HTTP {}", status.as_u16()));
    }
    let html = response
        .text()
        .await
        .map_err(|error| format!("读取豆包模型配置失败：{error}"))?;
    let data = super::super::extract_router_data(&html)
        .ok_or("豆包页面里没有找到模型配置（页面结构可能已变化）")?;
    parse_models(&data)
}

pub async fn load(chat: &mut Chat, refresh: bool) -> Result<WorkModels, String> {
    let cache = CACHE.get_or_init(|| Mutex::new(None));
    if !refresh {
        if let Ok(guard) = cache.lock() {
            if let Some(models) = guard.as_ref() {
                return Ok(models.clone());
            }
        }
    }
    let fresh = fetch_models(chat).await?;
    if let Ok(mut guard) = cache.lock() {
        *guard = Some(fresh.clone());
    }
    Ok(fresh)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn router_sample() -> Value {
        json!({
            "loaderData": {"chat_layout": {"chat_layout": {"actionBarBriefList": {"modeSelectData": {"modeSelectConfig": {
                "default_select_model_map": {"office": {"item_id": "9", "model_item_key": "9"}},
                "menu_item_list": [
                    {"model_item_key": "0", "name": "快速", "conversation_mode_list": ["chat", "creation"], "agent_mode": 2, "reasoning_effort_config": {"default_level": 3, "option_list": [{"level": 3, "name": "低"}]}},
                    {"model_item_key": "seed-2-2-preview", "name": "豆包 2.2 Turbo", "tag_list": [{"text": "限时优惠 0.05x"}], "conversation_mode_list": ["office", "creation"], "agent_mode": 1, "model_extra_params": {"memory_profile": "256k", "total_window_size": "256000"}, "reasoning_effort_config": {"default_level": 5, "option_list": [{"level": 3, "name": "低"}, {"level": 4, "name": "中"}, {"level": 5, "name": "高"}]}},
                    {"model_item_key": "9", "name": "豆包 2.1 Auto", "tag_list": [{"text": "小额免费"}], "conversation_mode_list": ["office", "creation"], "agent_mode": 1, "model_extra_params": {"total_window_size": "256000"}, "reasoning_effort_config": {"default_level": 8, "option_list": [{"level": 8, "name": "自动"}, {"level": 3, "name": "低"}]}}
                ]
            }}}}}}
        })
    }

    #[test]
    fn keeps_only_work_models_with_tags_and_reasoning() {
        let parsed = parse_models(&router_sample()).unwrap();
        assert_eq!(parsed.default_key, "9");
        let keys: Vec<&str> = parsed.models.iter().map(|m| m.key.as_str()).collect();
        assert_eq!(keys, vec!["seed-2-2-preview", "9"]);
        assert_eq!(parsed.models[0].name, "豆包 2.2 Turbo");
        assert_eq!(parsed.models[0].tag, "限时优惠 0.05x");
        assert_eq!(parsed.models[0].default_reasoning, 5);
        assert_eq!(parsed.models[0].reasoning_options.len(), 3);
        assert_eq!(parsed.models[0].extra_params["total_window_size"], "256000");
        assert_eq!(parsed.models[1].tag, "小额免费");
        let value = serde_json::to_value(&parsed).unwrap();
        assert_eq!(value["models"][0]["reasoningOptions"][2]["name"], "高");
    }

    #[test]
    fn numeric_keys_and_missing_options_are_tolerated() {
        let data = json!({"loaderData": {"chat_layout": {"chat_layout": {"actionBarBriefList": {"modeSelectData": {"modeSelectConfig": {
            "menu_item_list": [{"model_item_key": 5, "name": "豆包 2.1 Pro", "conversation_mode_list": ["office"]}]
        }}}}}}});
        let parsed = parse_models(&data).unwrap();
        assert_eq!(parsed.models[0].key, "5");
        assert_eq!(parsed.default_key, "5");
        assert_eq!(parsed.models[0].reasoning_options[0].name, "自动");
    }

    #[test]
    fn missing_model_list_is_an_error() {
        assert!(parse_models(&json!({"loaderData": {}})).is_err());
    }
}
