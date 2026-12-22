//! 联网搜索与网页抓取，基于 ratatoskr 库。
//!
//! 两个工具：`web_search`（多引擎聚合，无需 API Key）、`web_fetch`（抓一页转文本，
//! 带 SSRF 防护）。Ratatoskr 实例持有缓存、限速和熔断状态，所以长期复用同一个。

use serde_json::{json, Value};
use std::sync::{Arc, OnceLock};

use ratatoskr::engine::meta::{Member, Meta};
use ratatoskr::engine::{
    brave, duckduckgo, google, grokipedia, search_api, wikipedia, yahoo, yandex, Engine,
};
use ratatoskr::{Ratatoskr, Settings, Sources};

const MAX_FETCH_CHARS: usize = 30_000;

/// 一次搜索最多等这么久。库内部是多引擎聚合，单个引擎慢就会拖住整体，
/// 这里兜一层硬超时，宁可少几个引擎的结果也别让用户干等。
const SEARCH_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(8);

/// 每次启动复用一份，缓存和熔断状态才有意义。
///
/// 自己拼 Ratatoskr 的引擎表而不是 `Ratatoskr::standard`：把 Bing 换成
/// 双部署竞速版（www.bing.com / cn.bing.com），其余组合与上游一致。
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

pub fn tool_names() -> Vec<&'static str> {
    vec!["web_search", "web_fetch"]
}

pub fn tools() -> Value {
    json!([
        {
            "name": "web_search",
            "description": "联网搜索网页，多个搜索引擎聚合去重，无需 API Key。需要最新信息、官方文档、新闻时用。返回标题、URL 和摘要；要看全文再用 web_fetch。",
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
        }
    ])
}

pub async fn call(tool: &str, arguments: &Value) -> Result<String, String> {
    match tool {
        "web_search" => search(arguments).await,
        "web_fetch" => fetch(arguments).await,
        other => Err(format!("未知联网工具: {other}")),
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
        // 二进制 PDF 不适合塞回模型；正文也许缺失时让模型换别的来源。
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
    #[tokio::test]
    #[ignore]
    async fn live_search_returns_results() {
        let out = super::call("web_search", &serde_json::json!({"query": "rust tokio", "limit": 3}))
            .await
            .expect("搜索应成功");
        assert!(out.contains("http"), "{out}");
    }
}
