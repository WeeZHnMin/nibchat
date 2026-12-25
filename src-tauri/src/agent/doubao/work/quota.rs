use serde::Serialize;
use serde_json::{json, Value};

use super::super::client::{Chat, BASE};
use super::super::util::quote;

const PATH: &str = "/alice/commerce/sale/subscription/quota/summary/";

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkQuotaItem {
    pub title: String,
    pub total: String,
    pub used: String,
    pub used_percent: f64,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkQuota {
    pub remaining: String,
    pub items: Vec<WorkQuotaItem>,
}

fn text(value: Option<&Value>) -> Option<String> {
    let value = value?;
    value
        .as_str()
        .map(str::to_string)
        .or_else(|| value.as_i64().map(|number| number.to_string()))
        .or_else(|| value.as_f64().map(|number| number.to_string()))
}

pub fn parse_quota(value: &Value) -> Result<WorkQuota, String> {
    let code = value.get("code").and_then(Value::as_i64).unwrap_or(0);
    if code != 0 {
        let message = value
            .get("message")
            .and_then(Value::as_str)
            .or_else(|| value.get("msg").and_then(Value::as_str))
            .unwrap_or("豆包额度接口返回错误");
        return Err(message.to_string());
    }
    let data = value
        .get("data")
        .ok_or("豆包额度接口没有返回数据")?;
    let remaining = text(data.get("quota_remaining_amount"))
        .filter(|value| !value.trim().is_empty())
        .ok_or("豆包额度数据里没有可用额度")?;
    let usage = data
        .get("quota_blance_usage")
        .or_else(|| data.get("quota_balance_usage"))
        .and_then(Value::as_array);
    let items = usage
        .map(|rows| {
            rows.iter()
                .filter_map(|row| {
                    Some(WorkQuotaItem {
                        title: row.get("title")?.as_str()?.to_string(),
                        total: text(row.get("total_amount")).unwrap_or_default(),
                        used: text(row.get("used_amount")).unwrap_or_default(),
                        used_percent: row
                            .get("used_percent")
                            .and_then(Value::as_f64)
                            .unwrap_or(0.0),
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    Ok(WorkQuota { remaining, items })
}

pub async fn fetch(chat: &mut Chat) -> Result<WorkQuota, String> {
    chat.ensure_fresh_token().await;
    let mut query = chat.identity().query_string(&chat.ms_token_value().to_string());
    if let Some(index) = query.find("&a_bogus=") {
        query.truncate(index);
    }
    let body = json!({"product_line": "membership"}).to_string();
    let signature = chat.sign_query(&query, &body);
    let url = format!("{BASE}{PATH}?{query}&a_bogus={}", quote(&signature));
    let cookie = chat.identity().cookie_header();
    let user_agent = chat.identity().user_agent();
    if cookie.is_empty() || user_agent.is_empty() {
        return Err("豆包登录态不完整，请重新登录".into());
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
        .timeout(std::time::Duration::from_secs(20))
        .send()
        .await
        .map_err(|error| format!("获取豆包可用额度失败：{error}"))?;

    let set_cookies: Vec<String> = response
        .headers()
        .get_all(reqwest::header::SET_COOKIE)
        .iter()
        .filter_map(|value| value.to_str().ok().map(str::to_string))
        .collect();
    if !set_cookies.is_empty() {
        if let Err(error) = chat.identity_mut().merge_set_cookies(&set_cookies) {
            eprintln!("[doubao-work] 保存额度接口返回的 Cookie 失败：{error}");
        }
    }
    let rotated = response
        .headers()
        .get("x-ms-token")
        .and_then(|value| value.to_str().ok())
        .map(str::to_string);
    if let Some(token) = rotated {
        chat.adopt_ms_token(&token);
    }

    let status = response.status();
    if !status.is_success() {
        if matches!(status.as_u16(), 401 | 403) {
            return Err("豆包登录态已失效，请重新登录".into());
        }
        return Err(format!("获取豆包可用额度失败：HTTP {}", status.as_u16()));
    }
    let value: Value = response
        .json()
        .await
        .map_err(|error| format!("解析豆包可用额度失败：{error}"))?;
    parse_quota(&value)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> Value {
        json!({
            "data": {
                "quota_remaining_amount": "3,193",
                "quota_blance_usage": [
                    {"category": 3, "title": "赠送", "total_amount": "3,200", "used_amount": "7", "used_percent": 0}
                ]
            },
            "code": 0,
            "msg": "",
            "message": ""
        })
    }

    #[test]
    fn reads_remaining_and_breakdown() {
        let quota = parse_quota(&fixture()).unwrap();
        assert_eq!(quota.remaining, "3,193");
        assert_eq!(quota.items.len(), 1);
        assert_eq!(quota.items[0].title, "赠送");
        assert_eq!(quota.items[0].total, "3,200");
        assert_eq!(quota.items[0].used, "7");
        let value = serde_json::to_value(&quota).unwrap();
        assert_eq!(value["remaining"], "3,193");
        assert_eq!(value["items"][0]["usedPercent"], 0.0);
    }

    #[test]
    fn missing_remaining_is_an_error() {
        assert!(parse_quota(&json!({"data": {}, "code": 0})).is_err());
        assert_eq!(
            parse_quota(&json!({"data": {}, "code": 7100, "message": "未登录"})).unwrap_err(),
            "未登录"
        );
    }
}
