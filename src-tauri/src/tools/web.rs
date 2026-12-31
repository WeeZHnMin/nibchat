//! 联网搜索与网页抓取。
//!
//! `web_search`（ratatoskr 多引擎聚合，无需 API Key）与 `web_fetch`（抓一页转文本）；
//! `web_map` / `web_crawl` 通过 NibChat-Server 的 `/api/firecrawl/*` 中转（Firecrawl，
//! 固定 API Key：`NIBCHAT_FIRECRAWL_API_KEY`，构建期或运行期环境变量）。

use serde_json::{json, Value};
use std::time::Duration;

use ratatoskr::engine::meta::{Member, Meta};
use ratatoskr::engine::{
    brave, duckduckgo, google, grokipedia, search_api, wikipedia, yahoo, yandex, Engine,
};
use ratatoskr::{Ratatoskr, Settings, Sources};

use crate::feature::account;

const FIRECRAWL_API_KEY_ENV: &str = "NIBCHAT_FIRECRAWL_API_KEY";
const CONNECT_TIMEOUT_SECS: u64 = 8;
const REQUEST_TIMEOUT_SECS: u64 = 120;
const MAX_CRAWL_OUTPUT_CHARS: usize = 60_000;
const MAX_MAP_LINES: usize = 500;
const DEFAULT_CRAWL_WAIT_SECS: u64 = 120;

const MAX_FETCH_CHARS: usize = 30_000;

const SEARCH_TIMEOUT: Duration = Duration::from_secs(8);

/// 每次启动复用一份，缓存和熔断状态才有意义。
fn engine() -> &'static Ratatoskr {
    static ENGINE: OnceLock<Ratatoskr> = OnceLock::new();
    ENGINE.get_or_init(|| {
        let sources = Sources::from_env();
        let settings = Settings::default();
        let http = ratatoskr::engine::http_client(settings.timeout);

        let meta = vec![
            Member::encyclopedia(Arc::new(wikipedia::Wikipedia::best_page(http.clone(), "en"))),
            Member::encyclopedia(Arc::new(grokipedia::Grokipedia::new(http.clone()))),
            Member::web(Arc::new(yahoo::Yahoo::new(settings.timeout)), "bing"),
            Member::web(Arc::new(duckduckgo::DuckDuckGo::new(settings.timeout)), "bing"),
            Member::web(Arc::new(crate::tools::bing_dual::DualBing::new(settings.timeout)), "bing"),
            Member::web(Arc::new(yandex::Yandex::new(settings.timeout)), "yandex"),
        ];
        let mut engines: Vec<Arc<dyn Engine>> = vec![Arc::new(Meta::new(
            meta,
            settings.cooldown,
            settings.min_interval,
        ))];
        if let Some(base) = sources.search_api_url.as_deref().filter(|u| !u.trim().is_empty()) {
            engines.push(Arc::new(search_api::SearchApi::new(http.clone(), base.trim())));
        }
        if let Some(key) = sources.brave_key.as_deref().filter(|k| !k.trim().is_empty()) {
            engines.push(Arc::new(brave::Brave::new(http.clone(), key.trim())));
        }
        if let (Some(key), Some(cx)) = (sources.google_key.as_deref(), sources.google_cx.as_deref()) {
            let (key, cx) = (key.trim(), cx.trim());
            if !key.is_empty() && !cx.is_empty() {
                engines.push(Arc::new(google::Google::new(http.clone(), key, cx)));
            }
        }
        engines.push(Arc::new(wikipedia::Wikipedia::new(http, "en")));

        Ratatoskr::new(engines, settings.clone())
            .with_verticals(ratatoskr::Verticals::standard(&settings), &settings)
    })
}

use std::sync::{Arc, OnceLock};

pub fn tool_names() -> Vec<&'static str> {
    vec!["web_search", "web_fetch", "web_map", "web_crawl"]
}

pub fn tools() -> Value {
    json!([
        {
            "name": "web_search",
            "description": "联网搜索网页，多个搜索引擎聚合去重，无需 API Key。需要最新信息、官方文档、新闻时用。返回标题、URL 和摘要；要看全文再用 web_fetch 或 web_crawl。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "query": { "type": "string", "description": "搜索关键词" },
                    "limit": { "type": "integer", "description": "返回条数，默认 5，最多 10" }
                },
                "required": ["query"]
            }
        },
        {
            "name": "web_fetch",
            "description": "抓取一个公网 URL 的正文并转成纯文本。不能访问本机或内网地址。用于读 web_search 返回的链接全文。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "url": { "type": "string", "description": "要抓取的网页地址（http/https）" }
                },
                "required": ["url"]
            }
        },
        {
            "name": "web_map",
            "description": "列出一个网站的 URL 列表（sitemap 加起始页），适合先了解一个站点有哪些页面，再用 web_crawl 抓取正文。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "url": { "type": "string", "description": "站点起始 URL（http/https）" },
                    "search": { "type": "string", "description": "可选：只保留 URL 中包含该关键词的条目" },
                    "limit": { "type": "integer", "description": "最多返回多少条 URL，默认 100，最大 500" },
                    "include_subdomains": { "type": "boolean", "description": "是否包含子域名，默认 true" },
                    "sitemap": { "type": "string", "description": "sitemap 策略：include / skip / only，默认 include" }
                },
                "required": ["url"]
            }
        },
        {
            "name": "web_crawl",
            "description": "抓取一个网站的若干页面并返回每页的 Markdown 正文（单个站点内按链接爬取，不是全网搜索）。提交任务后自动等待完成；可用 limit / max_depth / include_paths / exclude_paths 控制范围。需要抓单个已知页面时也可以用 limit=1。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "url": { "type": "string", "description": "起始 URL（http/https）" },
                    "limit": { "type": "integer", "description": "最多抓取多少页，默认 5，最大 50" },
                    "max_depth": { "type": "integer", "description": "最大爬取深度，默认 2" },
                    "include_paths": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "只抓取路径匹配这些正则的页面"
                    },
                    "exclude_paths": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "跳过路径匹配这些正则的页面"
                    }
                },
                "required": ["url"]
            }
        }
    ])
}

pub async fn call(app: &tauri::AppHandle, tool: &str, arguments: &Value) -> Result<String, String> {
    match tool {
        "web_search" => search(arguments).await,
        "web_fetch" => fetch(arguments).await,
        "web_map" => map(app, arguments).await,
        "web_crawl" => crawl(app, arguments).await,
        other => Err(format!("未知联网工具: {other}")),
    }
}

fn api_key() -> String {
    std::env::var(FIRECRAWL_API_KEY_ENV)
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .or_else(|| {
            option_env!("NIBCHAT_FIRECRAWL_API_KEY")
                .map(|value| value.trim().to_string())
                .filter(|value| !value.is_empty())
        })
        .unwrap_or_default()
}

fn client(timeout_secs: u64) -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(CONNECT_TIMEOUT_SECS))
        .timeout(Duration::from_secs(timeout_secs.max(1).min(REQUEST_TIMEOUT_SECS)))
        .build()
        .map_err(|error| format!("无法初始化网络客户端：{error}"))
}

fn translate_status(status: u16, body: &str) -> String {
    let parsed: Value = serde_json::from_str(body).unwrap_or(Value::Null);
    let error = parsed
        .get("error")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();
    match status {
        401 => "网页抓取服务鉴权失败（API Key 无效或缺失）".into(),
        503 if error.contains("not configured") => "服务端未配置网页抓取密钥（FIRECRAWL_API_KEY）".into(),
        503 => "网页抓取服务暂时不可用，请稍后再试".into(),
        502 => "网页抓取服务暂时不可用，请稍后再试".into(),
        _ if !error.is_empty() => format!("网页抓取失败（HTTP {status}）：{error}"),
        _ => format!("网页抓取失败（HTTP {status}）"),
    }
}

async fn post_json(
    http: &reqwest::Client,
    base: &str,
    path: &str,
    key: &str,
    body: &Value,
    timeout_secs: u64,
) -> Result<Value, String> {
    let url = format!("{}{path}", base.trim_end_matches('/'));
    let response = tokio::time::timeout(
        Duration::from_secs(timeout_secs.max(1)),
        http.post(&url)
            .header("X-API-Key", key)
            .timeout(Duration::from_secs(timeout_secs.max(1).min(REQUEST_TIMEOUT_SECS)))
            .json(body)
            .send(),
    )
    .await
    .map_err(|_| "请求网页抓取服务超时".to_string())?
    .map_err(|error| format!("连接网页抓取服务失败：{error}"))?;
    let status = response.status().as_u16();
    let text = response.text().await.map_err(|error| format!("读取响应失败：{error}"))?;
    if !(200..300).contains(&status) {
        return Err(translate_status(status, &text));
    }
    serde_json::from_str(&text).map_err(|error| format!("网页抓取服务返回了无法解析的内容：{error}"))
}

async fn get_json(
    http: &reqwest::Client,
    base: &str,
    path: &str,
    key: &str,
    timeout_secs: u64,
) -> Result<Value, String> {
    let url = format!("{}{path}", base.trim_end_matches('/'));
    let response = tokio::time::timeout(
        Duration::from_secs(timeout_secs.max(1)),
        http.get(&url)
            .header("X-API-Key", key)
            .timeout(Duration::from_secs(timeout_secs.max(1).min(REQUEST_TIMEOUT_SECS)))
            .send(),
    )
    .await
    .map_err(|_| "请求网页抓取服务超时".to_string())?
    .map_err(|error| format!("连接网页抓取服务失败：{error}"))?;
    let status = response.status().as_u16();
    let text = response.text().await.map_err(|error| format!("读取响应失败：{error}"))?;
    if !(200..300).contains(&status) {
        return Err(translate_status(status, &text));
    }
    serde_json::from_str(&text).map_err(|error| format!("网页抓取服务返回了无法解析的内容：{error}"))
}

fn arg_timeout(arguments: &Value, default: u64) -> u64 {
    arguments
        .get("timeout_secs")
        .and_then(Value::as_u64)
        .filter(|value| *value > 0)
        .unwrap_or(default)
}

fn string_array(arguments: &Value, key: &str) -> Vec<String> {
    arguments
        .get(key)
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .map(|item| item.trim().to_string())
                .filter(|item| !item.is_empty())
                .collect()
        })
        .unwrap_or_default()
}

fn build_map_body(arguments: &Value, url: &str) -> Value {
    let mut body = json!({ "url": url });
    if let Some(search) = arguments.get("search").and_then(Value::as_str).map(str::trim).filter(|v| !v.is_empty()) {
        body["search"] = json!(search);
    }
    let limit = arguments
        .get("limit")
        .and_then(Value::as_u64)
        .unwrap_or(100)
        .clamp(1, 500);
    body["limit"] = json!(limit);
    if let Some(include) = arguments.get("include_subdomains").and_then(Value::as_bool) {
        body["includeSubdomains"] = json!(include);
    }
    if let Some(sitemap) = arguments.get("sitemap").and_then(Value::as_str).map(str::trim).filter(|v| !v.is_empty()) {
        body["sitemap"] = json!(sitemap);
    }
    body
}

fn build_crawl_body(arguments: &Value, url: &str) -> Value {
    let limit = arguments
        .get("limit")
        .and_then(Value::as_u64)
        .unwrap_or(5)
        .clamp(1, 50);
    let mut body = json!({
        "url": url,
        "limit": limit,
        "scrapeOptions": { "formats": ["markdown"], "onlyMainContent": true }
    });
    if let Some(depth) = arguments.get("max_depth").and_then(Value::as_u64) {
        body["maxDepth"] = json!(depth);
    }
    let include = string_array(arguments, "include_paths");
    if !include.is_empty() {
        body["includePaths"] = json!(include);
    }
    let exclude = string_array(arguments, "exclude_paths");
    if !exclude.is_empty() {
        body["excludePaths"] = json!(exclude);
    }
    body
}

fn format_map_result(body: &Value) -> String {
    let links = body
        .get("links")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    if links.is_empty() {
        return "没有找到任何 URL。".into();
    }
    let mut lines: Vec<String> = Vec::new();
    for item in links.iter().take(MAX_MAP_LINES) {
        let url = item
            .get("url")
            .and_then(Value::as_str)
            .or_else(|| item.as_str())
            .unwrap_or("");
        if !url.is_empty() {
            lines.push(url.to_string());
        }
    }
    let mut out = format!("共 {} 个 URL：\n{}", links.len(), lines.join("\n"));
    if links.len() > lines.len() {
        out.push_str(&format!("\n…还有 {} 个未列出（请用 limit 或 search 缩小范围）", links.len() - lines.len()));
    }
    out
}

fn crawl_title(data: &Value) -> String {
    data.get("metadata")
        .and_then(|meta| meta.get("title"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or("（无标题）")
        .to_string()
}

fn crawl_url(data: &Value) -> String {
    data.get("metadata")
        .and_then(|meta| meta.get("sourceURL").or_else(|| meta.get("url")))
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string()
}

fn crawl_markdown(data: &Value) -> String {
    if let Some(markdown) = data.get("markdown").and_then(Value::as_str) {
        return markdown.trim().to_string();
    }
    data.get("content")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string()
}

fn format_crawl_result(body: &Value) -> String {
    let pages = body
        .get("data")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let status = body.get("status").and_then(Value::as_str).unwrap_or("unknown");
    let total = body.get("total").and_then(Value::as_u64).unwrap_or(pages.len() as u64);
    let completed = body.get("completed").and_then(Value::as_u64).unwrap_or(pages.len() as u64);
    let errors = body
        .get("errors")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    if pages.is_empty() {
        let mut out = format!("任务状态 {status}，完成 {completed}/{total}，没有抓取到页面。");
        if !errors.is_empty() {
            out.push_str(&format!("\n错误：{}", errors.iter().map(|item| item.to_string()).collect::<Vec<_>>().join("；")));
        }
        return out;
    }
    let mut out = format!("抓取完成 {completed}/{total} 页（状态 {status}）：");
    let mut used = 0usize;
    for (index, data) in pages.iter().enumerate() {
        let title = crawl_title(data);
        let url = crawl_url(data);
        let markdown = crawl_markdown(data);
        if used >= MAX_CRAWL_OUTPUT_CHARS {
            out.push_str(&format!("\n\n…（输出已达 {MAX_CRAWL_OUTPUT_CHARS} 字上限，剩余 {} 页未展示）", pages.len() - index));
            break;
        }
        let header = format!("\n\n--- [{}/{}] {} · {} ---\n", index + 1, pages.len(), title, url);
        let remaining = MAX_CRAWL_OUTPUT_CHARS.saturating_sub(used + header.chars().count());
        if remaining == 0 {
            out.push_str(&format!("\n\n…（输出已达 {MAX_CRAWL_OUTPUT_CHARS} 字上限，剩余 {} 页未展示）", pages.len() - index));
            break;
        }
        let chars: Vec<char> = markdown.chars().collect();
        let piece: String = chars.iter().take(remaining).collect();
        used += header.chars().count() + piece.chars().count();
        out.push_str(&header);
        out.push_str(&piece);
        if chars.len() > remaining {
            out.push_str(&format!("\n…（本页原文 {} 字，已截断）", chars.len()));
        }
    }
    if !errors.is_empty() {
        out.push_str(&format!("\n\n部分页面抓取失败：{}", errors.iter().map(|item| item.to_string()).collect::<Vec<_>>().join("；")));
    }
    out
}

async fn map(app: &tauri::AppHandle, arguments: &Value) -> Result<String, String> {
    let url = arguments
        .get("url")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or("缺少 url 参数")?;
    let key = api_key();
    if key.is_empty() {
        return Err(format!("未配置 {FIRECRAWL_API_KEY_ENV}"));
    }
    let base = account::server_base(app);
    let timeout = arg_timeout(arguments, 60);
    let http = client(timeout)?;
    let body = build_map_body(arguments, url);
    let reply = post_json(&http, &base, "/api/firecrawl/map", &key, &body, timeout).await?;
    if reply.get("success").and_then(Value::as_bool) == Some(false) {
        let error = reply.get("error").and_then(Value::as_str).unwrap_or("未知错误");
        return Err(format!("网页抓取失败：{error}"));
    }
    Ok(format_map_result(&reply))
}

async fn crawl(app: &tauri::AppHandle, arguments: &Value) -> Result<String, String> {
    let url = arguments
        .get("url")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or("缺少 url 参数")?;
    let key = api_key();
    if key.is_empty() {
        return Err(format!("未配置 {FIRECRAWL_API_KEY_ENV}"));
    }
    let base = account::server_base(app);
    let timeout = arg_timeout(arguments, DEFAULT_CRAWL_WAIT_SECS);
    let http = client(timeout)?;
    let body = build_crawl_body(arguments, url);
    let started = post_json(&http, &base, "/api/firecrawl/crawl", &key, &body, timeout).await?;
    if started.get("success").and_then(Value::as_bool) == Some(false) {
        let error = started.get("error").and_then(Value::as_str).unwrap_or("未知错误");
        return Err(format!("网页抓取失败：{error}"));
    }
    let job_id = started
        .get("id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or("网页抓取服务没有返回任务 id")?;
    let deadline = std::time::Instant::now() + Duration::from_secs(timeout.saturating_sub(2).max(4));
    let path = format!("/api/firecrawl/crawl/{job_id}");
    loop {
        let status = get_json(&http, &base, &path, &key, 30).await?;
        let state = status.get("status").and_then(Value::as_str).unwrap_or("unknown");
        if matches!(state, "completed" | "failed" | "cancelled") {
            let mut out = format_crawl_result(&status);
            if state == "failed" || state == "cancelled" {
                out.push_str(&format!("\n任务状态：{state}（id {job_id}）"));
            }
            return Ok(out);
        }
        if std::time::Instant::now() >= deadline {
            return Ok(format!(
                "任务仍在进行中（状态 {state}，完成 {}/{}，id {job_id}）。可以稍后再试或缩小抓取范围。",
                status.get("completed").and_then(Value::as_u64).unwrap_or(0),
                status.get("total").and_then(Value::as_u64).unwrap_or(0),
            ));
        }
        tokio::time::sleep(Duration::from_millis(800)).await;
    }
}

async fn search(arguments: &Value) -> Result<String, String> {
    let query = arguments
        .get("query")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or("缺少 query 参数")?;
    let limit = arguments
        .get("limit")
        .and_then(Value::as_u64)
        .unwrap_or(5)
        .clamp(1, 10) as usize;

    let outcome = tokio::time::timeout(SEARCH_TIMEOUT, engine().search(query, limit))
        .await
        .map_err(|_| format!("搜索超时（{} 秒），换个关键词再试", SEARCH_TIMEOUT.as_secs()))?
        .map_err(|failure| format!("搜索失败：{failure}"))?;

    if outcome.hits.is_empty() {
        return Err(format!("没有搜到与「{query}」相关的结果"));
    }

    let mut out = format!("搜索「{query}」（{}）\n", outcome.provenance());
    for (index, hit) in outcome.hits.iter().enumerate() {
        out.push_str(&format!(
            "\n{}. {}\n   {}\n   {}\n",
            index + 1,
            hit.title,
            hit.url,
            hit.snippet.trim()
        ));
    }
    Ok(out)
}

async fn fetch(arguments: &Value) -> Result<String, String> {
    let url = arguments
        .get("url")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or("缺少 url 参数")?;

    let page = engine()
        .fetch(url)
        .await
        .map_err(|error| format!("抓取失败：{error}"))?;
    if page.pdf.is_some() {
        if page.text.trim().is_empty() {
            return Err("这是 PDF，没有可提取的文字层".into());
        }
    }

    let total = page.text.chars().count();
    let mut text: String = page.text.chars().take(MAX_FETCH_CHARS).collect();
    if total > MAX_FETCH_CHARS {
        text.push_str(&format!(
            "\n\n…（原文 {total} 字，已截断到 {MAX_FETCH_CHARS}）"
        ));
    }

    let title = page.title.unwrap_or_default();
    let mut out = format!("标题：{}\n地址：{}\n\n{text}", title, page.url);
    if page.truncated {
        out.push_str("\n\n（页面本身内容被截断）");
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tool_names_cover_search_fetch_and_firecrawl() {
        let names = tool_names();
        assert_eq!(names, vec!["web_search", "web_fetch", "web_map", "web_crawl"]);
        let schema = tools();
        let schema_names: Vec<String> = schema
            .as_array()
            .unwrap()
            .iter()
            .map(|tool| tool["name"].as_str().unwrap().to_string())
            .collect();
        assert_eq!(schema_names, vec!["web_search", "web_fetch", "web_map", "web_crawl"]);
    }

    #[test]
    fn map_body_carries_optional_fields() {
        let body = build_map_body(
            &json!({ "search": "docs", "limit": 999, "include_subdomains": false, "sitemap": "only" }),
            "https://example.com",
        );
        assert_eq!(body["url"], "https://example.com");
        assert_eq!(body["search"], "docs");
        assert_eq!(body["limit"], 500);
        assert_eq!(body["includeSubdomains"], false);
        assert_eq!(body["sitemap"], "only");

        let plain = build_map_body(&json!({}), "https://example.com");
        assert_eq!(plain["limit"], 100);
        assert!(plain.get("search").is_none());
        assert!(plain.get("includeSubdomains").is_none());
    }

    #[test]
    fn crawl_body_carries_limits_and_paths() {
        let body = build_crawl_body(
            &json!({ "limit": 3, "max_depth": 4, "include_paths": ["/docs/.*"], "exclude_paths": ["/login"] }),
            "https://example.com",
        );
        assert_eq!(body["url"], "https://example.com");
        assert_eq!(body["limit"], 3);
        assert_eq!(body["maxDepth"], 4);
        assert_eq!(body["includePaths"], json!(["/docs/.*"]));
        assert_eq!(body["excludePaths"], json!(["/login"]));
        assert_eq!(body["scrapeOptions"]["formats"], json!(["markdown"]));

        let capped = build_crawl_body(&json!({ "limit": 200 }), "https://example.com");
        assert_eq!(capped["limit"], 50);
        let plain = build_crawl_body(&json!({}), "https://example.com");
        assert_eq!(plain["limit"], 5);
        assert!(plain.get("maxDepth").is_none());
    }

    #[test]
    fn formats_map_links_and_crawl_pages() {
        let mapped = format_map_result(&json!({
            "success": true,
            "links": [{ "url": "https://example.com/a" }, { "url": "https://example.com/b" }]
        }));
        assert!(mapped.contains("共 2 个 URL"), "{mapped}");
        assert!(mapped.contains("https://example.com/a"), "{mapped}");
        assert_eq!(format_map_result(&json!({ "links": [] })), "没有找到任何 URL。");

        let crawled = format_crawl_result(&json!({
            "status": "completed",
            "total": 2,
            "completed": 2,
            "data": [
                { "metadata": { "title": "首页", "sourceURL": "https://example.com/" }, "markdown": "正文一" },
                { "metadata": { "title": "文档", "url": "https://example.com/docs" }, "markdown": "正文二" }
            ]
        }));
        assert!(crawled.contains("抓取完成 2/2 页"), "{crawled}");
        assert!(crawled.contains("首页 · https://example.com/"), "{crawled}");
        assert!(crawled.contains("正文一"), "{crawled}");
        assert!(crawled.contains("文档 · https://example.com/docs"), "{crawled}");

        let failed = format_crawl_result(&json!({
            "status": "failed", "total": 1, "completed": 0, "data": [], "errors": ["boom"]
        }));
        assert!(failed.contains("状态 failed"), "{failed}");
        assert!(failed.contains("boom"), "{failed}");
    }

    #[test]
    fn crawl_output_respects_char_budget() {
        let long = "字".repeat(MAX_CRAWL_OUTPUT_CHARS + 1000);
        let crawled = format_crawl_result(&json!({
            "status": "completed", "total": 3, "completed": 3,
            "data": [
                { "metadata": { "title": "a", "sourceURL": "https://a" }, "markdown": long },
                { "metadata": { "title": "b", "sourceURL": "https://b" }, "markdown": "b" },
                { "metadata": { "title": "c", "sourceURL": "https://c" }, "markdown": "c" }
            ]
        }));
        assert!(crawled.contains("截断"), "{crawled:.300}");
        assert!(crawled.contains("剩余"), "{crawled:.500}");
        assert!(crawled.chars().count() < MAX_CRAWL_OUTPUT_CHARS + 500, "{}", crawled.chars().count());
    }

    #[test]
    fn status_errors_are_translated() {
        assert!(translate_status(401, "{}").contains("鉴权失败"));
        assert!(translate_status(503, r#"{"error":"firecrawl api key not configured"}"#).contains("未配置"));
        assert!(translate_status(502, "{}").contains("暂时不可用"));
        assert!(translate_status(400, r#"{"error":"bad"}"#).contains("bad"));
    }
}
