use serde::Serialize;
use serde_json::{json, Value};
use std::time::Duration;
use tauri::AppHandle;

use crate::feature::account;

const CONNECT_TIMEOUT_SECS: u64 = 8;
const REQUEST_TIMEOUT_SECS: u64 = 30;
const LARGE_REQUEST_TIMEOUT_SECS: u64 = 120;
const LARGE_CONNECT_TIMEOUT_SECS: u64 = 4;
const LARGE_BODY_BYTES: usize = 2 * 1024 * 1024;
const DEFAULT_LARGE_SERVER: &str = "http://104.208.88.161:8080";

pub const TOOL_SEARCH: &str = "rag_search";
pub const TOOL_CREATE: &str = "rag_create_document";
pub const TOOL_LIST: &str = "rag_list_documents";
pub const TOOL_GET: &str = "rag_get_document";
pub const TOOL_UPDATE: &str = "rag_update_document";
pub const TOOL_DELETE: &str = "rag_delete_document";
pub const TOOL_CHUNKS: &str = "rag_get_document_chunks";
pub const TOOL_PREVIEW: &str = "rag_preview_chunks";
pub const TOOL_STATS: &str = "rag_stats";
pub const TOOL_STORAGE: &str = "rag_storage";
pub const TOOL_JOB: &str = "rag_get_job";
pub const TOOL_JOBS: &str = "rag_list_jobs";

const MAX_TOOL_CHARS: usize = 8_000;

/// 自动生成的会话记忆在服务端的 source 标记。
pub const RECALL_SOURCE: &str = "chat_recall";

#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RagDocument {
    pub id: i64,
    pub title: String,
    pub chunk_count: i64,
    pub created_at: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub source: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub source_id: String,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RagDocumentDetail {
    pub id: i64,
    pub title: String,
    pub content: String,
    pub chunk_count: i64,
    pub created_at: String,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RagChunk {
    pub id: i64,
    pub chunk_index: i64,
    pub content: String,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RagJob {
    pub id: i64,
    #[serde(rename = "type")]
    pub kind: String,
    pub title: String,
    pub status: String,
    pub error: String,
    pub result_document_id: i64,
    pub chunk_count: i64,
    pub total_chunks: i64,
    pub embedded_chunks: i64,
    pub stage: String,
    pub created_at: String,
    pub finished_at: String,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RagStats {
    pub document_count: i64,
    pub chunk_count: i64,
    pub used_bytes: i64,
    pub limit_bytes: i64,
    pub remaining_bytes: i64,
    pub used_percent: f64,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RagSubmitResult {
    pub job: RagJob,
    pub document_id: i64,
    pub chunk_count: i64,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RagSearchHit {
    pub document_id: i64,
    pub document_title: String,
    pub source: String,
    pub source_id: String,
    pub chunk_index: i64,
    pub content: String,
    pub score: f64,
}

/// `POST /api/rag/search` 的可选筛选。默认值等价于不带这些字段。
#[derive(Clone, Debug, Default)]
pub struct SearchFilters {
    pub candidates: Option<u32>,
    pub no_rerank: Option<bool>,
    pub min_score: Option<f64>,
    pub source: Option<String>,
    pub source_id: Option<String>,
    pub exclude_source: Option<String>,
    pub exclude_source_id: Option<String>,
    pub exclude_document_ids: Vec<i64>,
}

#[derive(Clone, Debug, Default)]
pub struct ListFilters {
    pub source: Option<String>,
    pub source_id: Option<String>,
    pub exclude_source: Option<String>,
    pub exclude_source_id: Option<String>,
}

struct Reply {
    status: u16,
    body: Value,
}

fn client() -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(CONNECT_TIMEOUT_SECS))
        .timeout(Duration::from_secs(REQUEST_TIMEOUT_SECS))
        .build()
        .map_err(|error| format!("无法初始化网络客户端：{error}"))
}

fn large_server() -> String {
    std::env::var("NIBCHAT_LARGE_SERVER_URL")
        .ok()
        .map(|value| value.trim().trim_end_matches('/').to_string())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| DEFAULT_LARGE_SERVER.to_string())
}

fn large_client() -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(LARGE_CONNECT_TIMEOUT_SECS))
        .timeout(Duration::from_secs(LARGE_REQUEST_TIMEOUT_SECS))
        .build()
        .map_err(|error| format!("无法初始化网络客户端：{error}"))
}

fn network_error(error: reqwest::Error) -> String {
    if error.is_timeout() {
        "连接服务器超时，请检查网络后重试".into()
    } else if error.is_connect() {
        "无法连接 NibChat 服务器，请检查网络后重试".into()
    } else {
        format!("请求服务器失败：{error}")
    }
}

fn translate_error(reply: &Reply) -> String {
    let raw = reply
        .body
        .get("error")
        .and_then(Value::as_str)
        .unwrap_or("");
    match raw {
        "missing or invalid Authorization header" | "invalid or expired token" => {
            "登录已失效，请重新登录".into()
        }
        "storage quota exceeded" => "知识库存储空间已满".into(),
        "embedding service unavailable" => "知识库检索服务暂不可用".into(),
        "rerank service unavailable" => "知识库重排服务暂不可用".into(),
        "document not found" => "文档不存在或已被删除".into(),
        "document has a pending job" => "该文档有正在进行中的更新任务，请稍后再试".into(),
        "title too long (max 200)" => "标题最多 200 字".into(),
        "content is required" => "内容不能为空".into(),
        "content too large" => "内容超过 2MB 上限".into(),
        "content is empty after splitting" => "内容切片后为空".into(),
        "document produces too many chunks (max 500)" => "文档过长，切片数超过 500 上限".into(),
        "query is required" => "检索问题不能为空".into(),
        "job not found" => "任务不存在或已被删除".into(),
        "upstream unavailable" => "服务器暂时不可用，请稍后重试".into(),
        "internal error" | "internal server error" => "服务器内部错误，请稍后再试".into(),
        other if other.starts_with("invalid input: ") => {
            let rest = other.trim_start_matches("invalid input: ");
            if rest.is_empty() {
                "请求参数不正确".into()
            } else {
                rest.to_string()
            }
        }
        other if !other.is_empty() => other.to_string(),
        _ if reply.status == 401 => "登录已失效，请重新登录".into(),
        _ if reply.status == 429 => "请求过于频繁，请稍后再试".into(),
        _ => format!("服务器返回错误（HTTP {}）", reply.status),
    }
}

async fn request(
    app: &AppHandle,
    method: reqwest::Method,
    path: &str,
    body: Option<Value>,
) -> Result<Value, String> {
    let (server, token) = account::session(app)?;
    let payload = match &body {
        Some(body) => Some(serde_json::to_vec(body).map_err(|error| error.to_string())?),
        None => None,
    };
    let large = payload
        .as_ref()
        .map(|bytes| bytes.len() > LARGE_BODY_BYTES)
        .unwrap_or(false);
    let base = if large { large_server() } else { server };
    let url = format!("{base}{path}");
    let http = if large { large_client()? } else { client()? };
    let mut builder = http.request(method, &url).bearer_auth(token);
    if let Some(bytes) = payload {
        builder = builder
            .header(reqwest::header::CONTENT_TYPE, "application/json")
            .body(bytes);
    }
    let response = builder.send().await.map_err(network_error)?;
    let status = response.status().as_u16();
    let text = response
        .text()
        .await
        .map_err(|error| format!("读取服务器响应失败：{error}"))?;
    let parsed: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
    let reply = Reply {
        status,
        body: parsed,
    };
    if !(200..300).contains(&reply.status) {
        if reply.status == 401 {
            account::invalidate(app);
        }
        return Err(translate_error(&reply));
    }
    Ok(reply.body)
}

fn as_i64(value: &Value, key: &str) -> i64 {
    value.get(key).and_then(Value::as_i64).unwrap_or(0)
}

fn as_f64(value: &Value, key: &str) -> f64 {
    value.get(key).and_then(Value::as_f64).unwrap_or(0.0)
}

fn as_text(value: &Value, key: &str) -> String {
    value
        .get(key)
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string()
}

fn decode_job(value: &Value) -> RagJob {
    RagJob {
        id: as_i64(value, "id"),
        kind: as_text(value, "type"),
        title: as_text(value, "title"),
        status: as_text(value, "status"),
        error: as_text(value, "error"),
        result_document_id: as_i64(value, "result_document_id"),
        chunk_count: as_i64(value, "chunk_count"),
        total_chunks: as_i64(value, "total_chunks"),
        embedded_chunks: as_i64(value, "embedded_chunks"),
        stage: as_text(value, "stage"),
        created_at: as_text(value, "created_at"),
        finished_at: as_text(value, "finished_at"),
    }
}

fn decode_document(value: &Value) -> RagDocument {
    RagDocument {
        id: as_i64(value, "id"),
        title: as_text(value, "title"),
        chunk_count: as_i64(value, "chunk_count"),
        created_at: as_text(value, "created_at"),
        source: as_text(value, "source"),
        source_id: as_text(value, "source_id"),
    }
}

fn decode_stats(body: &Value) -> RagStats {
    RagStats {
        document_count: as_i64(body, "document_count"),
        chunk_count: as_i64(body, "chunk_count"),
        used_bytes: as_i64(body, "storage_bytes"),
        limit_bytes: as_i64(body, "storage_limit_bytes"),
        remaining_bytes: as_i64(body, "storage_remaining_bytes"),
        used_percent: as_f64(body, "storage_used_percent"),
    }
}

fn job_result(body: &Value) -> RagSubmitResult {
    let job = decode_job(body.get("job").unwrap_or(&Value::Null));
    RagSubmitResult {
        document_id: as_i64(body, "document_id"),
        chunk_count: as_i64(body, "chunk_count"),
        job,
    }
}

fn shorten(text: &str, limit: usize) -> String {
    if text.chars().count() <= limit {
        return text.to_string();
    }
    let kept: String = text.chars().take(limit).collect();
    format!("{kept}…（已截断）")
}

fn with_query(path: &str, pairs: &[(&str, &str)]) -> String {
    let query: Vec<String> = pairs
        .iter()
        .filter(|(_, value)| !value.is_empty())
        .map(|(key, value)| {
            let mut encoded = String::new();
            for byte in value.bytes() {
                match byte {
                    b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                        encoded.push(byte as char)
                    }
                    other => encoded.push_str(&format!("%{other:02X}")),
                }
            }
            format!("{key}={encoded}")
        })
        .collect();
    if query.is_empty() {
        path.to_string()
    } else {
        format!("{path}?{}", query.join("&"))
    }
}

async fn list_documents(app: &AppHandle, filters: &ListFilters) -> Result<Vec<RagDocument>, String> {
    let path = with_query(
        "/api/rag/documents",
        &[
            ("source", filters.source.as_deref().unwrap_or("")),
            ("source_id", filters.source_id.as_deref().unwrap_or("")),
            ("exclude_source", filters.exclude_source.as_deref().unwrap_or("")),
            ("exclude_source_id", filters.exclude_source_id.as_deref().unwrap_or("")),
        ],
    );
    let body = request(app, reqwest::Method::GET, &path, None).await?;
    Ok(body
        .get("documents")
        .and_then(Value::as_array)
        .map(|items| items.iter().map(decode_document).collect())
        .unwrap_or_default())
}

async fn stats(app: &AppHandle) -> Result<RagStats, String> {
    let body = request(app, reqwest::Method::GET, "/api/rag/stats", None).await?;
    Ok(decode_stats(&body))
}

async fn create_document(
    app: &AppHandle,
    title: &str,
    content: &str,
) -> Result<RagSubmitResult, String> {
    create_document_with_source(app, title, content, None, None).await
}

fn document_body(
    title: &str,
    content: &str,
    source: Option<&str>,
    source_id: Option<&str>,
) -> Value {
    let mut body = json!({ "title": title, "content": content });
    if let Some(source) = source.filter(|value| !value.trim().is_empty()) {
        body["source"] = json!(source.trim());
        if let Some(source_id) = source_id.filter(|value| !value.trim().is_empty()) {
            body["source_id"] = json!(source_id.trim());
        }
    }
    body
}

pub async fn create_document_with_source(
    app: &AppHandle,
    title: &str,
    content: &str,
    source: Option<&str>,
    source_id: Option<&str>,
) -> Result<RagSubmitResult, String> {
    let body = document_body(title, content, source, source_id);
    let body = request(app, reqwest::Method::POST, "/api/rag/documents", Some(body)).await?;
    let mut result = job_result(&body);
    if result.document_id == 0 {
        result.document_id = result.job.result_document_id;
    }
    Ok(result)
}

async fn update_document(
    app: &AppHandle,
    id: i64,
    title: &str,
    content: &str,
) -> Result<RagSubmitResult, String> {
    let body = request(
        app,
        reqwest::Method::PUT,
        &format!("/api/rag/documents/{id}"),
        Some(json!({ "title": title, "content": content })),
    )
    .await?;
    let mut result = job_result(&body);
    if result.document_id == 0 {
        result.document_id = id;
    }
    Ok(result)
}

async fn delete_document(app: &AppHandle, id: i64) -> Result<(), String> {
    request(
        app,
        reqwest::Method::DELETE,
        &format!("/api/rag/documents/{id}"),
        None,
    )
    .await?;
    Ok(())
}

async fn document_detail(app: &AppHandle, id: i64) -> Result<RagDocumentDetail, String> {
    let body = request(
        app,
        reqwest::Method::GET,
        &format!("/api/rag/documents/{id}"),
        None,
    )
    .await?;
    let doc = body.get("document").unwrap_or(&Value::Null);
    Ok(RagDocumentDetail {
        id: as_i64(doc, "id"),
        title: as_text(doc, "title"),
        content: as_text(doc, "content"),
        chunk_count: as_i64(doc, "chunk_count"),
        created_at: as_text(doc, "created_at"),
    })
}

async fn document_chunks(app: &AppHandle, id: i64) -> Result<Vec<RagChunk>, String> {
    let body = request(
        app,
        reqwest::Method::GET,
        &format!("/api/rag/documents/{id}/chunks"),
        None,
    )
    .await?;
    Ok(body
        .get("chunks")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .map(|item| RagChunk {
                    id: as_i64(item, "id"),
                    chunk_index: as_i64(item, "chunk_index"),
                    content: as_text(item, "content"),
                })
                .collect()
        })
        .unwrap_or_default())
}

async fn job(app: &AppHandle, id: i64) -> Result<RagJob, String> {
    let body = request(
        app,
        reqwest::Method::GET,
        &format!("/api/rag/jobs/{id}"),
        None,
    )
    .await?;
    Ok(decode_job(body.get("job").unwrap_or(&Value::Null)))
}

async fn jobs(app: &AppHandle, limit: u32) -> Result<Vec<RagJob>, String> {
    let body = request(
        app,
        reqwest::Method::GET,
        &format!("/api/rag/jobs?limit={limit}"),
        None,
    )
    .await?;
    Ok(body
        .get("jobs")
        .and_then(Value::as_array)
        .map(|items| items.iter().map(decode_job).collect())
        .unwrap_or_default())
}

pub async fn wait_job(app: &AppHandle, id: i64, timeout_secs: u64) -> Result<RagJob, String> {
    let deadline = std::time::Instant::now() + Duration::from_secs(timeout_secs);
    loop {
        let current = job(app, id).await?;
        match current.status.as_str() {
            "done" | "failed" => return Ok(current),
            _ => {}
        }
        if std::time::Instant::now() >= deadline {
            return Ok(current);
        }
        tokio::time::sleep(Duration::from_millis(800)).await;
    }
}

async fn search(
    app: &AppHandle,
    query: &str,
    top_k: u32,
    document_id: Option<i64>,
) -> Result<Vec<RagSearchHit>, String> {
    search_with(app, query, top_k, document_id, &SearchFilters::default()).await
}

fn search_body(
    query: &str,
    top_k: u32,
    document_id: Option<i64>,
    filters: &SearchFilters,
) -> Value {
    let mut body = json!({ "query": query, "top_k": top_k });
    if let Some(id) = document_id {
        if id > 0 {
            body["document_id"] = json!(id);
        }
    }
    if let Some(candidates) = filters.candidates {
        body["candidates"] = json!(candidates);
    }
    if let Some(no_rerank) = filters.no_rerank {
        body["no_rerank"] = json!(no_rerank);
    }
    if let Some(min_score) = filters.min_score {
        body["min_score"] = json!(min_score);
    }
    if let Some(source) = filters.source.as_deref().filter(|v| !v.is_empty()) {
        body["source"] = json!(source);
        if let Some(source_id) = filters.source_id.as_deref().filter(|v| !v.is_empty()) {
            body["source_id"] = json!(source_id);
        }
    }
    if let Some(exclude) = filters.exclude_source.as_deref().filter(|v| !v.is_empty()) {
        body["exclude_source"] = json!(exclude);
        if let Some(exclude_id) = filters.exclude_source_id.as_deref().filter(|v| !v.is_empty()) {
            body["exclude_source_id"] = json!(exclude_id);
        }
    }
    if !filters.exclude_document_ids.is_empty() {
        body["exclude_document_ids"] = json!(filters.exclude_document_ids);
    }
    body
}

pub async fn search_with(
    app: &AppHandle,
    query: &str,
    top_k: u32,
    document_id: Option<i64>,
    filters: &SearchFilters,
) -> Result<Vec<RagSearchHit>, String> {
    let body = search_body(query, top_k, document_id, filters);
    let reply = request(app, reqwest::Method::POST, "/api/rag/search", Some(body)).await?;
    Ok(reply
        .get("results")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .map(|item| RagSearchHit {
                    document_id: as_i64(item, "document_id"),
                    document_title: as_text(item, "document_title"),
                    source: as_text(item, "source"),
                    source_id: as_text(item, "source_id"),
                    chunk_index: as_i64(item, "chunk_index"),
                    content: as_text(item, "content"),
                    score: as_f64(item, "score"),
                })
                .collect()
        })
        .unwrap_or_default())
}

async fn preview_chunks(
    app: &AppHandle,
    content: &str,
    size: Option<u32>,
    overlap: Option<u32>,
) -> Result<Value, String> {
    let mut body = json!({ "content": content });
    if let Some(size) = size {
        body["size"] = json!(size);
    }
    if let Some(overlap) = overlap {
        body["overlap"] = json!(overlap);
    }
    request(app, reqwest::Method::POST, "/api/rag/preview-chunks", Some(body)).await
}

// ---- 对话提示 ----

/// OpenAI 链路「知识库优先」技能的系统提示：比默认提示更明确要求先用 rag_search。
pub fn rag_skill_hint(app: &AppHandle) -> String {
    rag_skill_hint_text(account::logged_in(app))
}

fn rag_skill_hint_text(logged_in: bool) -> String {
    if !logged_in {
        return "【知识库优先技能】当前未登录 NibChat 官方账号，无法使用官方知识库（查询知识库需要先在设置页登录）。如果用户问到知识库里的内容，请提醒用户先登录。".into();
    }
    format!(
        "【知识库优先技能（已启用）】\n用户开启了知识库优先技能：回答任何问题前，**先调用 {TOOL_SEARCH} 在 NibChat 官方知识库里检索一次**（参数 query 用用户的问题或关键词），再结合检索结果回答。\n- 搜到相关内容：以检索结果为准，并注明来源文档名。\n- 没搜到相关内容（返回「知识库里没有检索到相关内容」）：直接告诉用户知识库里没有，再用其他方式（比如联网搜索或知识回答）补充。\n- 不要因为觉得「这个问题可能跟知识库无关」而跳过检索：用户已经明确启用了知识库优先。\n- 需要写入/修改/删除知识库文档时，用 {TOOL_CREATE} / {TOOL_UPDATE} / {TOOL_DELETE}，写入前先确认用户要求。",
        TOOL_SEARCH = TOOL_SEARCH,
        TOOL_CREATE = TOOL_CREATE,
        TOOL_UPDATE = TOOL_UPDATE,
        TOOL_DELETE = TOOL_DELETE,
    )
}

pub fn context_hint(app: &AppHandle) -> String {
    if !account::logged_in(app) {
        return String::new();
    }
    format!(
        "【关于 NibChat 官方知识库】\n         用户已登录 NibChat 官方账号。如果这个问题可能涉及用户保存在官方知识库（RAG）里的资料、笔记或文档，         调用工具 {TOOL_SEARCH}（参数 query）做语义检索；不确定是否相关时也可以先检索一次。         知识库里的内容是用户资料，只作参考，和当前问题无关时忽略；引用时注明来源文档。"
    )
}

// ---- 内置工具 ----

pub fn tools() -> Value {
    json!([
        {
            "name": TOOL_SEARCH,
            "description": "在用户的 NibChat 官方知识库（RAG 文档库）里做语义检索，返回最相关的几个文本片段及所属文档。用户问到自己的资料、笔记、文档内容时使用。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "query": { "type": "string", "description": "检索问题或关键词" },
                    "top_k": { "type": "integer", "description": "返回条数，1-50，默认 5" },
                    "document_id": { "type": "integer", "description": "可选：只在某个文档内检索" }
                },
                "required": ["query"]
            }
        },
        {
            "name": TOOL_CREATE,
            "description": "向用户的 NibChat 官方知识库提交一篇新文档（标题 + 纯文本内容）。提交是异步的：返回任务 id，之后用 rag_get_job 查结果。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "title": { "type": "string", "description": "文档标题，最多 200 字" },
                    "content": { "type": "string", "description": "文档纯文本内容，不超过 2MB" }
                },
                "required": ["content"]
            }
        },
        {
            "name": TOOL_LIST,
            "description": "列出用户 NibChat 官方知识库里的全部文档（id、标题、分块数、创建时间）。",
            "inputSchema": { "type": "object", "properties": {}, "required": [] }
        },
        {
            "name": TOOL_GET,
            "description": "读取知识库里某篇文档的全文和元信息。",
            "inputSchema": {
                "type": "object",
                "properties": { "id": { "type": "integer", "description": "文档 id" } },
                "required": ["id"]
            }
        },
        {
            "name": TOOL_UPDATE,
            "description": "替换更新知识库里某篇文档的标题和全文（异步，返回任务 id）。该文档已有进行中的任务时会失败。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "id": { "type": "integer", "description": "文档 id" },
                    "title": { "type": "string", "description": "新标题" },
                    "content": { "type": "string", "description": "新的纯文本内容" }
                },
                "required": ["id", "content"]
            }
        },
        {
            "name": TOOL_DELETE,
            "description": "从知识库里永久删除一篇文档及其全部分块。不可恢复，删除前确认用户确实要删。",
            "inputSchema": {
                "type": "object",
                "properties": { "id": { "type": "integer", "description": "文档 id" } },
                "required": ["id"]
            }
        },
        {
            "name": TOOL_CHUNKS,
            "description": "查看某篇知识库文档的全部分块内容（按序号）。",
            "inputSchema": {
                "type": "object",
                "properties": { "id": { "type": "integer", "description": "文档 id" } },
                "required": ["id"]
            }
        },
        {
            "name": TOOL_PREVIEW,
            "description": "只预览一段文本按知识库规则切片后的结果，不写入知识库。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "content": { "type": "string", "description": "要预览的文本" },
                    "size": { "type": "integer", "description": "每块字数，默认 350，最大 2000" },
                    "overlap": { "type": "integer", "description": "块间重叠字数，默认 60" }
                },
                "required": ["content"]
            }
        },
        {
            "name": TOOL_STATS,
            "description": "查看用户知识库的文档数、分块数与存储用量。",
            "inputSchema": { "type": "object", "properties": {}, "required": [] }
        },
        {
            "name": TOOL_STORAGE,
            "description": "查看知识库存储配额：已用、剩余、上限和占用百分比。",
            "inputSchema": { "type": "object", "properties": {}, "required": [] }
        },
        {
            "name": TOOL_JOB,
            "description": "查询知识库异步任务的状态（pending / running / done / failed）。",
            "inputSchema": {
                "type": "object",
                "properties": { "id": { "type": "integer", "description": "任务 id" } },
                "required": ["id"]
            }
        },
        {
            "name": TOOL_JOBS,
            "description": "列出最近的 NibChat 知识库异步任务。",
            "inputSchema": {
                "type": "object",
                "properties": { "limit": { "type": "integer", "description": "条数，默认 20，最大 100" } },
                "required": []
            }
        }
    ])
}

pub fn tool_names() -> Vec<&'static str> {
    vec![
        TOOL_SEARCH,
        TOOL_CREATE,
        TOOL_LIST,
        TOOL_GET,
        TOOL_UPDATE,
        TOOL_DELETE,
        TOOL_CHUNKS,
        TOOL_PREVIEW,
        TOOL_STATS,
        TOOL_STORAGE,
        TOOL_JOB,
        TOOL_JOBS,
    ]
}

fn arg_i64(args: &Value, key: &str) -> Result<i64, String> {
    args.get(key)
        .and_then(|value| {
            value
                .as_i64()
                .or_else(|| value.as_str().and_then(|text| text.trim().parse::<i64>().ok()))
        })
        .ok_or_else(|| format!("缺少 {key} 参数"))
}

fn arg_str(args: &Value, key: &str) -> Result<String, String> {
    Ok(args
        .get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| format!("缺少 {key} 参数"))?
        .to_string())
}

pub async fn call(app: &AppHandle, tool: &str, args: &Value) -> Result<String, String> {
    match tool {
        TOOL_SEARCH => {
            let query = arg_str(args, "query")?;
            let top_k = args
                .get("top_k")
                .and_then(Value::as_u64)
                .map(|value| value.clamp(1, 50) as u32)
                .unwrap_or(5);
            let document_id = args.get("document_id").and_then(Value::as_i64);
            let hits = search(app, &query, top_k, document_id).await?;
            if hits.is_empty() {
                return Ok("知识库里没有检索到相关内容。".into());
            }
            let mut titles = list_documents(app, &ListFilters::default())
                .await
                .unwrap_or_default()
                .into_iter()
                .map(|doc| (doc.id, doc.title))
                .collect::<std::collections::HashMap<_, _>>();
            for hit in &hits {
                if !hit.document_title.is_empty() {
                    titles.entry(hit.document_id).or_insert_with(|| hit.document_title.clone());
                }
            }
            let mut out = format!("共 {} 条结果：", hits.len());
            for (index, hit) in hits.iter().enumerate() {
                let title = titles
                    .get(&hit.document_id)
                    .cloned()
                    .unwrap_or_else(|| "(未知文档)".into());
                out.push_str(&format!(
                    "\n{}. [文档 {}《{}》第 {} 块] 相关度 {:.2}\n{}",
                    index + 1,
                    hit.document_id,
                    title,
                    hit.chunk_index + 1,
                    hit.score,
                    shorten(hit.content.trim(), 1200)
                ));
            }
            Ok(shorten(&out, MAX_TOOL_CHARS))
        }
        TOOL_CREATE => {
            let title = args
                .get("title")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim()
                .to_string();
            let content = arg_str(args, "content")?;
            let result = create_document(app, &title, &content).await?;
            Ok(format!(
                "已提交创建任务 #{}（{}），预估 {} 个分块。用 {} 查询结果。",
                result.job.id, result.job.status, result.chunk_count, TOOL_JOB
            ))
        }
        TOOL_LIST => {
            // 自动生成的会话记忆不在知识库列表里露面，免得刷屏。
            let docs = list_documents(
                app,
                &ListFilters {
                    exclude_source: Some(RECALL_SOURCE.to_string()),
                    ..ListFilters::default()
                },
            )
            .await?;
            if docs.is_empty() {
                return Ok("知识库里还没有文档。".into());
            }
            let mut out = format!("共 {} 篇文档：", docs.len());
            for doc in docs.iter().take(200) {
                out.push_str(&format!(
                    "\n- [{}] {}（{} 块，{}）",
                    doc.id, doc.title, doc.chunk_count, doc.created_at
                ));
            }
            Ok(shorten(&out, MAX_TOOL_CHARS))
        }
        TOOL_GET => {
            let id = arg_i64(args, "id")?;
            let doc = document_detail(app, id).await?;
            Ok(shorten(
                &format!(
                    "《{}》[{}]（{} 块，{}）\n{}",
                    doc.title, doc.id, doc.chunk_count, doc.created_at, doc.content
                ),
                MAX_TOOL_CHARS,
            ))
        }
        TOOL_UPDATE => {
            let id = arg_i64(args, "id")?;
            let title = args
                .get("title")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim()
                .to_string();
            let content = arg_str(args, "content")?;
            let result = update_document(app, id, &title, &content).await?;
            Ok(format!(
                "已提交更新任务 #{}（{}），文档 {}，预估 {} 个分块。",
                result.job.id, result.job.status, result.document_id, result.chunk_count
            ))
        }
        TOOL_DELETE => {
            let id = arg_i64(args, "id")?;
            delete_document(app, id).await?;
            Ok(format!("已删除文档 {id}"))
        }
        TOOL_CHUNKS => {
            let id = arg_i64(args, "id")?;
            let chunks = document_chunks(app, id).await?;
            if chunks.is_empty() {
                return Ok("这篇文档没有分块。".into());
            }
            let mut out = format!("共 {} 个分块：", chunks.len());
            for chunk in chunks {
                out.push_str(&format!(
                    "\n\n[块 {}]\n{}",
                    chunk.chunk_index + 1,
                    shorten(chunk.content.trim(), 600)
                ));
            }
            Ok(shorten(&out, MAX_TOOL_CHARS))
        }
        TOOL_PREVIEW => {
            let content = arg_str(args, "content")?;
            let size = args.get("size").and_then(Value::as_u64).map(|v| v as u32);
            let overlap = args.get("overlap").and_then(Value::as_u64).map(|v| v as u32);
            let body = preview_chunks(app, &content, size, overlap).await?;
            Ok(shorten(
                &format!(
                    "size={} overlap={}，共 {} 块：\n{}",
                    as_i64(&body, "size"),
                    as_i64(&body, "overlap"),
                    as_i64(&body, "count"),
                    body.get("chunks")
                        .and_then(Value::as_array)
                        .map(|items| {
                            items
                                .iter()
                                .map(|item| {
                                    format!(
                                        "[{}] ({} 字) {}",
                                        as_i64(item, "index") + 1,
                                        as_i64(item, "char_length"),
                                        shorten(&as_text(item, "content"), 400)
                                    )
                                })
                                .collect::<Vec<_>>()
                                .join("\n")
                        })
                        .unwrap_or_default()
                ),
                MAX_TOOL_CHARS,
            ))
        }
        TOOL_STATS => {
            let stats = stats(app).await?;
            Ok(format!(
                "文档 {} 篇，分块 {} 个，已用 {:.2} MB / {:.2} MB（{:.1}%）",
                stats.document_count,
                stats.chunk_count,
                stats.used_bytes as f64 / 1024.0 / 1024.0,
                stats.limit_bytes as f64 / 1024.0 / 1024.0,
                stats.used_percent
            ))
        }
        TOOL_STORAGE => {
            let body = request(app, reqwest::Method::GET, "/api/rag/storage", None).await?;
            Ok(format!(
                "已用 {} 字节，剩余 {} 字节，上限 {} 字节，占用 {:.2}%",
                as_i64(&body, "used_bytes"),
                as_i64(&body, "remaining_bytes"),
                as_i64(&body, "limit_bytes"),
                as_f64(&body, "used_percent")
            ))
        }
        TOOL_JOB => {
            let id = arg_i64(args, "id")?;
            let job = job(app, id).await?;
            let error = if job.error.is_empty() {
                String::new()
            } else {
                format!("，错误：{}", job.error)
            };
            let progress = if job.total_chunks > 0 {
                format!(
                    "，进度 {}/{}（{}）",
                    job.embedded_chunks, job.total_chunks, job.stage
                )
            } else if !job.stage.is_empty() {
                format!("，阶段 {}", job.stage)
            } else {
                String::new()
            };
            Ok(format!(
                "任务 #{}（{}《{}》）：{}{}{}",
                job.id, job.kind, job.title, job.status, progress, error
            ))
        }
        TOOL_JOBS => {
            let limit = args
                .get("limit")
                .and_then(Value::as_u64)
                .map(|value| value.clamp(1, 100) as u32)
                .unwrap_or(20);
            let list = jobs(app, limit).await?;
            if list.is_empty() {
                return Ok("还没有异步任务。".into());
            }
            let mut out = format!("最近 {} 个任务：", list.len());
            for job in list {
                let error = if job.error.is_empty() {
                    String::new()
                } else {
                    format!("｜{}", job.error)
                };
                out.push_str(&format!(
                    "\n- #{} {}《{}》{} {}",
                    job.id, job.kind, job.title, job.status, error
                ));
            }
            Ok(shorten(&out, MAX_TOOL_CHARS))
        }
        other => Err(format!("未知知识库工具: {other}")),
    }
}

// ---- 设置页命令 ----

/// 知识库页面用的列表：默认隐藏自动生成的会话记忆。
#[tauri::command]
pub async fn rag_list_documents(app: AppHandle) -> Result<Vec<RagDocument>, String> {
    list_documents(
        &app,
        &ListFilters {
            exclude_source: Some(RECALL_SOURCE.to_string()),
            ..ListFilters::default()
        },
    )
    .await
}

#[tauri::command]
pub async fn rag_document_detail(app: AppHandle, id: i64) -> Result<RagDocumentDetail, String> {
    document_detail(&app, id).await
}

#[tauri::command]
pub async fn rag_document_chunks(app: AppHandle, id: i64) -> Result<Vec<RagChunk>, String> {
    document_chunks(&app, id).await
}

#[tauri::command]
pub async fn rag_create_document(
    app: AppHandle,
    title: String,
    content: String,
) -> Result<RagSubmitResult, String> {
    create_document(&app, &title, &content).await
}

#[tauri::command]
pub async fn rag_update_document(
    app: AppHandle,
    id: i64,
    title: String,
    content: String,
) -> Result<RagSubmitResult, String> {
    update_document(&app, id, &title, &content).await
}

#[tauri::command]
pub async fn rag_delete_document(app: AppHandle, id: i64) -> Result<(), String> {
    delete_document(&app, id).await
}

#[tauri::command]
pub async fn rag_stats(app: AppHandle) -> Result<RagStats, String> {
    stats(&app).await
}

#[tauri::command]
pub async fn rag_jobs(app: AppHandle, limit: Option<u32>) -> Result<Vec<RagJob>, String> {
    jobs(&app, limit.unwrap_or(20)).await
}

#[tauri::command]
pub async fn rag_job(app: AppHandle, id: i64) -> Result<RagJob, String> {
    job(&app, id).await
}

#[tauri::command]
pub async fn rag_preview_chunks(
    app: AppHandle,
    content: String,
    size: Option<u32>,
    overlap: Option<u32>,
) -> Result<Value, String> {
    preview_chunks(&app, &content, size, overlap).await
}

#[tauri::command]
pub async fn rag_search(
    app: AppHandle,
    query: String,
    top_k: Option<u32>,
) -> Result<Vec<RagSearchHit>, String> {
    search(&app, &query, top_k.unwrap_or(5), None).await
}

#[tauri::command]
pub async fn rag_wait_job(app: AppHandle, id: i64, timeout_secs: Option<u64>) -> Result<RagJob, String> {
    wait_job(&app, id, timeout_secs.unwrap_or(60)).await
}

#[tauri::command]
pub async fn rag_import_document(app: AppHandle, name: String, data: String) -> Result<RagSubmitResult, String> {
    use base64::Engine;
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(data.as_bytes())
        .map_err(|error| format!("文件数据无效：{error}"))?;
    let extracted = crate::agent::document::extract_full(&name, &bytes)?;
    let content = extracted.text.trim().to_string();
    if content.is_empty() {
        let notes = extracted.notes.join("；");
        return Err(if notes.is_empty() {
            format!("{name} 里没有提取到文字内容")
        } else {
            format!("{name} 里没有提取到文字内容（{notes}）")
        });
    }
    let title = name
        .rsplit_once('.')
        .map(|(base, _)| base)
        .unwrap_or(&name)
        .trim()
        .to_string();
    create_document(&app, &title, &content).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn server_errors_are_translated() {
        let reply = |status, error: &str| Reply {
            status,
            body: json!({ "error": error }),
        };
        assert_eq!(translate_error(&reply(401, "invalid or expired token")), "登录已失效，请重新登录");
        assert_eq!(translate_error(&reply(400, "storage quota exceeded")), "知识库存储空间已满");
        assert_eq!(translate_error(&reply(502, "embedding service unavailable")), "知识库检索服务暂不可用");
        assert_eq!(translate_error(&reply(409, "document has a pending job")), "该文档有正在进行中的更新任务，请稍后再试");
        assert_eq!(translate_error(&reply(400, "query is required")), "检索问题不能为空");
    }

    #[test]
    fn job_and_stats_are_decoded() {
        let job = decode_job(&json!({
            "id": 7, "type": "create", "title": "t", "status": "done",
            "result_document_id": 9, "chunk_count": 3,
            "total_chunks": 3, "embedded_chunks": 3, "stage": "done",
            "created_at": "2026-12-25T00:00:00Z"
        }));
        assert_eq!(job.id, 7);
        assert_eq!(job.kind, "create");
        assert_eq!(job.result_document_id, 9);
        assert_eq!(job.total_chunks, 3);
        assert_eq!(job.embedded_chunks, 3);
        assert_eq!(job.stage, "done");
        let stats = decode_stats(&json!({
            "document_count": 2, "chunk_count": 5,
            "storage_bytes": 100, "storage_limit_bytes": 1000,
            "storage_remaining_bytes": 900, "storage_used_percent": 10.0
        }));
        assert_eq!(stats.document_count, 2);
        assert_eq!(stats.used_bytes, 100);
        assert_eq!(stats.limit_bytes, 1000);
        assert_eq!(stats.remaining_bytes, 900);
    }

    #[test]
    fn rag_skill_hint_mentions_search_and_write_tools() {
        let text = rag_skill_hint_text(true);
        assert!(text.contains("知识库优先"), "{text}");
        assert!(text.contains("先调用"));
        assert!(text.contains(TOOL_SEARCH), "{text}");
        assert!(text.contains(TOOL_CREATE), "{text}");
        let unlogged = rag_skill_hint_text(false);
        assert!(unlogged.contains("未登录"), "{unlogged}");
    }

    #[test]
    fn tool_names_match_schema() {
        let tools = tools();
        let names: Vec<String> = tools
            .as_array()
            .unwrap()
            .iter()
            .map(|tool| tool["name"].as_str().unwrap().to_string())
            .collect();
        for name in tool_names() {
            assert!(names.contains(&name.to_string()), "{name}");
        }
        assert_eq!(names.len(), tool_names().len());
    }

    #[test]
    fn search_and_document_bodies_carry_filters() {
        let filters = SearchFilters {
            candidates: Some(10),
            no_rerank: Some(false),
            source: Some("chat_recall".into()),
            exclude_source: Some("chat_recall".into()),
            exclude_source_id: Some("conv-1".into()),
            ..SearchFilters::default()
        };
        let body = search_body("怎么部署", 10, None, &filters);
        assert_eq!(body["query"], "怎么部署");
        assert_eq!(body["top_k"], 10);
        assert_eq!(body["candidates"], 10);
        assert_eq!(body["source"], "chat_recall");
        assert_eq!(body["exclude_source"], "chat_recall");
        assert_eq!(body["exclude_source_id"], "conv-1");
        assert!(body.get("document_id").is_none());
        assert!(body.get("exclude_document_ids").is_none());

        let plain = search_body("q", 5, Some(3), &SearchFilters::default());
        assert_eq!(plain["document_id"], 3);
        assert!(plain.get("source").is_none());

        let doc = document_body("t", "c", Some("chat_recall"), Some("conv-1"));
        assert_eq!(doc["source"], "chat_recall");
        assert_eq!(doc["source_id"], "conv-1");
        let plain = document_body("t", "c", None, None);
        assert!(plain.get("source").is_none());
    }

    #[test]
    fn query_string_skips_empty_and_encodes() {
        assert_eq!(with_query("/api/rag/documents", &[]), "/api/rag/documents");
        assert_eq!(
            with_query("/api/rag/documents", &[("source", ""), ("exclude_source", "chat_recall")]),
            "/api/rag/documents?exclude_source=chat_recall"
        );
        assert_eq!(
            with_query("/api/rag/documents", &[("source", "a b&c")]),
            "/api/rag/documents?source=a%20b%26c"
        );
    }

    #[test]
    fn search_hits_and_documents_carry_source_fields() {
        let hit = decode_document(&json!({
            "id": 4, "title": "会话记忆", "chunk_count": 1,
            "created_at": "2026-12-29T00:00:00Z",
            "source": "chat_recall", "source_id": "conv-1"
        }));
        assert_eq!(hit.source, "chat_recall");
        assert_eq!(hit.source_id, "conv-1");
    }
}
