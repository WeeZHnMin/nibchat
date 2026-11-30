//! 豆包附件上传：ImageX / TOS 五步链路。
//!
//! 真机抓包（2026-11-30 21:31，Playwright + CDP，同一账号）确认的形状：
//!
//! ```text
//! 1. POST /alice/resource/prepare_upload          （21 参数 query + msToken + a_bogus）
//!      body {"tenant_id":"5","scene_id":"5","resource_type":1|2}
//!      → data.service_id / upload_path_prefix / upload_auth_token{access_key,secret_key,session_token}
//! 2. GET  /top/v1?Action=ApplyImageUpload          （AWS SigV4；不带 cookie）
//!      → Result.UploadAddress.StoreInfos[0]{StoreUri,Auth,UploadID}
//!        UploadHosts[] / SessionKey
//! 3. POST https://<UploadHost>/upload/v1/<StoreUri> （authorization: <上一步的 Auth>）
//!      content-crc32 / x-storage-u:<doubao_uid> / content-type: application/octet-stream
//!      content-disposition: attachment; filename="undefined"
//! 4. POST /top/v1?Action=CommitImageUpload         （AWS SigV4）
//!      body {"SessionKey":"..."} → Result.Results[].Uri/UriStatus + PluginResult(图片宽高/格式)
//! 5. POST /alice/message/pre_handle_v2_without_conv （21 参数 query + a_bogus）
//!      body {uplink_entity:{entity_type,entity_content:{file:{...}},identifier},bot_id,local_message_id}
//!      → data.pre_generate_id（同一条消息后续的 pre_handle 要带回去）
//! ```
//!
//! 三条容易搞错的规则：
//!
//! 1. **分组**：`prepare_upload` 按 `resource_type` 分组，每种类型只调一次（两个文档共用一次
//!    返回的 STS）；其余四步每个文件各一次。抓包里 2 个文档 = 1 次 prepare + 2 次 Apply
//!    + 2 次 PUT + 2 次 Commit + 2 次 pre_handle。
//! 2. **三套编号不要互相推**（全是照抄）：
//!    - `resource_type`：文档 1 / 图片 2（prepare_upload 用）
//!    - `entity_type` / `file.file_type`（pre_handle 用）：文档 1 / 图片 2
//!    - `attachment_block.type`（completion 用）：图片 1 / 文档 3
//! 3. **`pre_generate_id` 是回传的**：同一条消息的第一个附件 pre_handle 不带它，响应里给出，
//!    后续附件带回去。它不出现在 completion 请求体里（那里只认 identifier + uri）。
//!
//! 鉴权是双轨的：第 1/5 步走 doubao 自己的 21 参数 query + `a_bogus`（带 cookie），
//! 第 2/4 步走 AWS SigV4（用第 1 步发的 STS 临时凭证，**不带 cookie**），
//! 第 3 步走 TOS 的 SpaceKey JWT（`Auth`）。这里三套都实现了。

use std::time::{SystemTime, UNIX_EPOCH};

use md5::Md5;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use super::identity::Identity;
use super::sign::Abogus;
use super::util::quote;

pub const BASE: &str = "https://www.doubao.com";
const PREPARE_PATH: &str = "/alice/resource/prepare_upload";
const PRE_HANDLE_PATH: &str = "/alice/message/pre_handle_v2_without_conv";
const TOP_PATH: &str = "/top/v1";

/// AWS SigV4 的区域与服务名（抓包里写在 Credential 段里）。
const REGION: &str = "cn-north-1";
const SERVICE: &str = "imagex";

const CONNECT_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);
const REQUEST_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(60);

/// 附件类型。三套编号见模块注释，这里集中定义，避免调用方自己推。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Image,
    Document,
}

impl Kind {
    /// 按扩展名判类型。豆包网页端的 `accept` 列表就是判据。
    pub fn from_name(name: &str) -> Kind {
        let lower = name.to_ascii_lowercase();
        let ext = lower.rsplit('.').next().unwrap_or("");
        match ext {
            "png" | "jpg" | "jpeg" | "webp" | "gif" | "bmp" | "heic" => Kind::Image,
            _ => Kind::Document,
        }
    }

    /// prepare_upload 的 resource_type：文档 1 / 图片 2。
    fn resource_type(self) -> u8 {
        match self {
            Kind::Document => 1,
            Kind::Image => 2,
        }
    }

    /// pre_handle 的 entity_type 与 file.file_type：文档 1 / 图片 2。
    fn entity_type(self) -> i32 {
        match self {
            Kind::Document => 1,
            Kind::Image => 2,
        }
    }

    /// attachment_block.type：图片 1 / 文档 3。**和上面两套不是一回事**。
    pub fn attachment_type(self) -> i32 {
        match self {
            Kind::Image => 1,
            Kind::Document => 3,
        }
    }
}

/// 待上传的一个附件（已读进内存）。
pub struct Attachment {
    pub name: String,
    pub bytes: Vec<u8>,
}

impl Attachment {
    pub fn kind(&self) -> Kind {
        Kind::from_name(&self.name)
    }
}

/// 图片的真实尺寸/格式，来自 CommitImageUpload 的 PluginResult。
/// 网页端会把这三个字段填进 `attachment_block.image.image_ori`。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ImageMeta {
    pub width: i64,
    pub height: i64,
    pub format: String,
}

/// 上传完成的一个附件。
#[derive(Clone, Debug)]
pub struct Uploaded {
    pub kind: Kind,
    pub name: String,
    /// 贯穿 pre_handle 与 completion 的同一个 uuid。
    pub identifier: String,
    /// `tos-cn-i-<service>/<hash>.<ext>`，completion 里用它引用文件。
    pub store_uri: String,
    pub size: usize,
    /// 仅图片有。
    pub image: Option<ImageMeta>,
}

/// 一批上传结果。
///
/// `local_message_id` 必须由 completion 的附件消息复用——抓包确认：
/// 附件消息的 `local_message_id` 与每个 pre_handle 的 `local_message_id` 是同一个值。
/// 各自生成会让服务端把「预处理过的文件」和「这条消息」对不上号。
#[derive(Clone, Debug, Default)]
pub struct UploadBatch {
    pub local_message_id: String,
    pub items: Vec<Uploaded>,
}

impl UploadBatch {
    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }
}

// ---------------------------------------------------------------- 加密原语

fn sha256_hex(data: &[u8]) -> String {
    let digest = Sha256::digest(data);
    hex(&digest)
}

fn md5_hex(data: &[u8]) -> String {
    let digest = Md5::digest(data);
    hex(&digest)
}

/// `content-crc32` 要的就是这个：小写 hex，无前缀。
fn crc32_hex(data: &[u8]) -> String {
    let mut hasher = crc32fast::Hasher::new();
    hasher.update(data);
    format!("{:08x}", hasher.finalize())
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// HMAC-SHA256。`hmac` crate 不在依赖里，而算法就这几行，自己拼比加依赖划算。
fn hmac_sha256(key: &[u8], data: &[u8]) -> [u8; 32] {
    const BLOCK: usize = 64;

    let mut key_block = [0u8; BLOCK];
    if key.len() > BLOCK {
        key_block[..32].copy_from_slice(&Sha256::digest(key));
    } else {
        key_block[..key.len()].copy_from_slice(key);
    }

    let mut inner = Vec::with_capacity(BLOCK + data.len());
    let mut outer = Vec::with_capacity(BLOCK + 32);
    for byte in key_block {
        inner.push(byte ^ 0x36);
        outer.push(byte ^ 0x5c);
    }
    inner.extend_from_slice(data);

    outer.extend_from_slice(&Sha256::digest(&inner));
    Sha256::digest(&outer).into()
}

// ---------------------------------------------------------------- AWS SigV4

/// prepare_upload 发下来的 STS 临时凭证。
struct Sts {
    access_key: String,
    secret_key: String,
    session_token: String,
}

/// SigV4 一次签名产出的三个 header 值。
struct Signed {
    authorization: String,
    amz_date: String,
    /// POST 才需要发；GET 时为 None（用 UNSIGNED-PAYLOAD，不签这个 header）。
    body_hash: Option<String>,
}

/// 把 unix 秒拆成 UTC 的 (年, 月, 日, 时, 分, 秒)。
///
/// 不引 chrono：只为了格式化成 `20261130T133130Z`，为这个拉一个时间库不划算。
/// 算法是 Howard Hinnant 的 civil_from_days。
fn utc_parts(secs: u64) -> (i64, u32, u32, u32, u32, u32) {
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    let (hour, minute, second) = (rem / 3_600, (rem % 3_600) / 60, rem % 60);

    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let year = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let month = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let year = if month <= 2 { year + 1 } else { year };

    (
        year,
        month,
        day,
        hour as u32,
        minute as u32,
        second as u32,
    )
}

/// 生成 SigV4 需要的两个时间串：`20261130T133130Z` 与 `20261130`。
fn amz_clocks() -> (String, String) {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|value| value.as_secs())
        .unwrap_or(0);
    let (year, month, day, hour, minute, second) = utc_parts(secs);
    let date = format!("{year:04}{month:02}{day:02}");
    let stamp = format!("{date}T{hour:02}{minute:02}{second:02}Z");
    (stamp, date)
}

/// AWS SigV4 签名。
///
/// `payload` 为 Some 表示 POST（签 `x-amz-content-sha256`，值是该 body 的 sha256）；
/// 为 None 表示 GET（用 `UNSIGNED-PAYLOAD`，且这个 header 不进 SignedHeaders）。
/// 抓包里 ApplyImageUpload(GET) 与 CommitImageUpload(POST) 的 SignedHeaders 差异正是这个。
fn sigv4_sign(method: &str, path: &str, query: &[(String, String)], sts: &Sts, payload: Option<&[u8]>) -> Signed {
    let (amz_date, date) = amz_clocks();
    let body_hash = payload.map(sha256_hex);

    // CanonicalQueryString：按 key 的字节序排序（同 key 按 value），RFC3986 编码。
    let mut pairs: Vec<(String, String)> = query
        .iter()
        .map(|(key, value)| (quote(key), quote(value)))
        .collect();
    pairs.sort();
    let canonical_query = pairs
        .iter()
        .map(|(key, value)| format!("{key}={value}"))
        .collect::<Vec<_>>()
        .join("&");

    // CanonicalHeaders 与 SignedHeaders 必须指向同一批 header，且按名字排序。
    let mut headers: Vec<(String, String)> = vec![
        ("x-amz-date".to_string(), amz_date.clone()),
        ("x-amz-security-token".to_string(), sts.session_token.clone()),
    ];
    if let Some(hash) = &body_hash {
        headers.push(("x-amz-content-sha256".to_string(), hash.clone()));
    }
    headers.sort_by(|left, right| left.0.cmp(&right.0));

    let canonical_headers: String = headers
        .iter()
        .map(|(name, value)| format!("{name}:{value}\n"))
        .collect();
    let signed_headers = headers
        .iter()
        .map(|(name, _)| name.as_str())
        .collect::<Vec<_>>()
        .join(";");

    let payload_hash = body_hash
        .clone()
        // GET 没有 body，但**不能**用 "UNSIGNED-PAYLOAD"：那要求请求里显式声明
        // （X-Amz-Content-Sha256 query param 或同名 header），而抓包里两者都没有。
        // 网关按标准规则算空串的 sha256，用 UNSIGNED-PAYLOAD 会直接 SignatureDoesNotMatch。
        .unwrap_or_else(|| sha256_hex(b""));

    let canonical_request = format!(
        "{method}\n{path}\n{canonical_query}\n{canonical_headers}\n{signed_headers}\n{payload_hash}"
    );

    let scope = format!("{date}/{REGION}/{SERVICE}/aws4_request");
    let string_to_sign = format!(
        "AWS4-HMAC-SHA256\n{amz_date}\n{scope}\n{}",
        sha256_hex(canonical_request.as_bytes())
    );

    let mut key = Vec::with_capacity(sts.secret_key.len() + 4);
    key.extend_from_slice(b"AWS4");
    key.extend_from_slice(sts.secret_key.as_bytes());
    let k_date = hmac_sha256(&key, date.as_bytes());
    let k_region = hmac_sha256(&k_date, REGION.as_bytes());
    let k_service = hmac_sha256(&k_region, SERVICE.as_bytes());
    let k_signing = hmac_sha256(&k_service, b"aws4_request");
    let signature = hex(&hmac_sha256(&k_signing, string_to_sign.as_bytes()));

    Signed {
        authorization: format!(
            "AWS4-HMAC-SHA256 Credential={}/{scope}, SignedHeaders={signed_headers}, Signature={signature}",
            sts.access_key
        ),
        amz_date,
        body_hash,
    }
}

// ---------------------------------------------------------------- 五步链路

/// prepare_upload 的返回：一个 service 的 STS + 服务 id。
struct Prepared {
    service_id: String,
    sts: Sts,
}

/// ApplyImageUpload 的返回：一个文件的落地位置与上传凭据。
struct Applied {
    store_uri: String,
    auth: String,
    upload_host: String,
    session_key: String,
}

fn http_client() -> Result<reqwest::Client, String> {
    super::util::install_crypto_provider();
    reqwest::Client::builder()
        .connect_timeout(CONNECT_TIMEOUT)
        .timeout(REQUEST_TIMEOUT)
        // 固定 HTTP/1.1：这几个端点都是简单的一发一收，不需要 h2，
        // 也让 TOS 直传的 body 编码方式与 curl 保持一致（便于对照排查）。
        .http1_only()
        .build()
        .map_err(|error| format!("初始化上传客户端失败：{error}"))
}

/// 10 位随机串，对应抓包里的 `s=ufnk0biyqri`（防缓存，参与 SigV4 的 query）。
fn random_token(len: usize) -> String {
    const ALPHABET: &[u8] = b"abcdefghijklmnopqrstuvwxyz0123456789";
    let bytes = uuid::Uuid::new_v4().into_bytes();
    (0..len)
        .map(|index| ALPHABET[bytes[index % bytes.len()] as usize % ALPHABET.len()] as char)
        .collect()
}

/// 按路径取值。数字段用来索引数组（`["StoreInfos","0","StoreUri"]`），
/// 其它段索引对象。`Value::get` 不认数组下标，所以这里要分开处理。
fn json_at<'a>(value: &'a Value, path: &[&str]) -> Option<&'a Value> {
    let mut node = value;
    for key in path {
        node = match node {
            Value::Array(items) => items.get(key.parse::<usize>().ok()?)?,
            _ => node.get(*key)?,
        };
    }
    Some(node)
}

/// 上传链路的调试日志。`NIBCHAT_DOUBAO_DEBUG=1` 时打开——和 client.rs 的 SSE 日志一个开关。
fn debug() -> bool {
    std::env::var("NIBCHAT_DOUBAO_DEBUG").is_ok()
}

fn string_at(value: &Value, path: &[&str]) -> String {
    json_at(value, path)
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string()
}

/// 把 reqwest 的错误展开成能定位问题的文案。
///
/// `Display` 只给顶层（"error sending request for url (...)"），而这句话可能是
/// 连接被拒、TLS 握手失败、证书不受信、超时、DNS 失败中的任意一种。不展开 source 链
/// 就只能瞎猜——这几种的修法完全不同。
fn describe(error: &reqwest::Error) -> String {
    let mut parts: Vec<String> = vec![error.to_string()];
    let mut source: Option<&(dyn std::error::Error + 'static)> = std::error::Error::source(error);
    while let Some(cause) = source {
        let text = cause.to_string();
        if !parts.iter().any(|item| item == &text) {
            parts.push(text);
        }
        source = cause.source();
    }

    let mut flags: Vec<&str> = Vec::new();
    if error.is_timeout() {
        flags.push("超时");
    }
    if error.is_connect() {
        flags.push("连接失败");
    }
    if error.is_body() {
        flags.push("请求体");
    }
    if error.is_decode() {
        flags.push("解码");
    }
    if !flags.is_empty() {
        parts.push(format!("[{}]", flags.join("/")));
    }
    parts.join(" ← ")
}

/// 把 ImageX 网关的错误体压成一行。
///
/// `{"ResponseMetadata":{"Error":{"CodeN":100010,"Code":"SignatureDoesNotMatch",...}}}`
/// 这类响应 HTTP 状态可能是 200，所以不能只看状态码。
fn gateway_error(text: &str) -> Option<String> {
    let value: Value = serde_json::from_str(text).ok()?;
    let error = value.get("ResponseMetadata")?.get("Error")?;
    let code = error.get("Code").and_then(Value::as_str).unwrap_or("");
    let number = error.get("CodeN").and_then(Value::as_i64);
    let message = error.get("Message").and_then(Value::as_str).unwrap_or("");
    if code.is_empty() && number.is_none() {
        return None;
    }
    Some(match number {
        Some(number) => format!("{code}({number}) {message}"),
        None => format!("{code} {message}"),
    })
}

/// 第 1 步：拿一个 service 的 STS 临时凭证。
///
/// 按文件类型分组后每种类型只调一次——抓包里 2 个文档共用一次返回的凭证。
async fn prepare(
    http: &reqwest::Client,
    identity: &Identity,
    ms_token: &str,
    abogus: &mut Abogus,
    kind: Kind,
) -> Result<Prepared, String> {
    let query = identity.query_string(ms_token);
    let body = json!({
        "tenant_id": "5",
        "scene_id": "5",
        "resource_type": kind.resource_type(),
    })
    .to_string();
    let signature = abogus.sign(&query, &body);
    let url = format!("{BASE}{PREPARE_PATH}?{query}&a_bogus={}", quote(&signature));

    let response = http
        .post(url)
        .header(reqwest::header::CONTENT_TYPE, "application/json")
        .header(reqwest::header::USER_AGENT, identity.user_agent())
        .header(reqwest::header::REFERER, format!("{BASE}/chat/"))
        .header(reqwest::header::COOKIE, identity.cookie_header())
        .body(body)
        .send()
        .await
        .map_err(|error| format!("prepare_upload 请求失败：{}", describe(&error)))?;

    let status = response.status();
    let text = response.text().await.unwrap_or_default();
    if !status.is_success() {
        let snippet: String = text.chars().take(300).collect();
        return Err(format!("prepare_upload 返回 {status}：{snippet}"));
    }

    let value: Value = serde_json::from_str(&text)
        .map_err(|error| format!("prepare_upload 响应不是 JSON：{error}"))?;
    if let Some(code) = value.get("code").and_then(Value::as_i64) {
        if code != 0 {
            return Err(format!(
                "prepare_upload 业务失败：code={code} msg={}",
                string_at(&value, &["msg"])
            ));
        }
    }

    let data = value.get("data").unwrap_or(&Value::Null);
    let service_id = string_at(data, &["service_id"]);
    if service_id.is_empty() {
        return Err("prepare_upload 没返回 service_id".into());
    }
    let sts = Sts {
        access_key: string_at(data, &["upload_auth_token", "access_key"]),
        secret_key: string_at(data, &["upload_auth_token", "secret_key"]),
        session_token: string_at(data, &["upload_auth_token", "session_token"]),
    };
    if sts.access_key.is_empty() || sts.secret_key.is_empty() || sts.session_token.is_empty() {
        return Err("prepare_upload 没返回完整的 STS 凭证".into());
    }

    Ok(Prepared { service_id, sts })
}

/// 第 2 步：申请一个文件的 StoreUri 与上传凭据。
async fn apply(
    http: &reqwest::Client,
    prepared: &Prepared,
    attachment: &Attachment,
) -> Result<Applied, String> {
    let extension = format!(
        ".{}",
        attachment
            .name
            .rsplit('.')
            .next()
            .unwrap_or("bin")
            .to_ascii_lowercase()
    );
    let query: Vec<(String, String)> = vec![
        ("Action".into(), "ApplyImageUpload".into()),
        ("Version".into(), "2018-08-01".into()),
        ("ServiceId".into(), prepared.service_id.clone()),
        ("NeedFallback".into(), "true".into()),
        ("FileSize".into(), attachment.bytes.len().to_string()),
        ("FileExtension".into(), extension),
        ("s".into(), random_token(10)),
    ];
    let signed = sigv4_sign("GET", TOP_PATH, &query, &prepared.sts, None);

    let url = format!(
        "{BASE}{TOP_PATH}?{}",
        query
            .iter()
            .map(|(key, value)| format!("{}={}", quote(key), quote(value)))
            .collect::<Vec<_>>()
            .join("&")
    );
    let response = http
        .get(url)
        .header(reqwest::header::AUTHORIZATION, signed.authorization)
        .header("x-amz-date", signed.amz_date)
        .header("x-amz-security-token", &prepared.sts.session_token)
        .header(reqwest::header::USER_AGENT, "Mozilla/5.0")
        .send()
        .await
        .map_err(|error| format!("ApplyImageUpload 请求失败：{}", describe(&error)))?;

    let status = response.status();
    let text = response.text().await.unwrap_or_default();
    if !status.is_success() {
        let snippet: String = text.chars().take(300).collect();
        return Err(format!("ApplyImageUpload 返回 {status}：{snippet}"));
    }

    let value: Value = serde_json::from_str(&text)
        .map_err(|error| format!("ApplyImageUpload 响应不是 JSON：{error}"))?;
    if let Some(error) = gateway_error(&text) {
        return Err(format!("ApplyImageUpload 网关拒绝：{error}"));
    }
    let address = json_at(&value, &["Result", "UploadAddress"])
        .ok_or_else(|| format!("ApplyImageUpload 缺 UploadAddress：{}", text.chars().take(200).collect::<String>()))?;

    let store_uri = string_at(address, &["StoreInfos", "0", "StoreUri"]);
    let auth = string_at(address, &["StoreInfos", "0", "Auth"]);
    let session_key = string_at(address, &["SessionKey"]);
    let upload_host = address
        .get("UploadHosts")
        .and_then(Value::as_array)
        .and_then(|hosts| hosts.first())
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();

    if store_uri.is_empty() || auth.is_empty() {
        return Err("ApplyImageUpload 没返回 StoreUri/Auth".into());
    }
    if upload_host.is_empty() {
        return Err("ApplyImageUpload 没返回 UploadHosts".into());
    }

    Ok(Applied {
        store_uri,
        auth,
        upload_host,
        session_key,
    })
}

/// 第 3 步：把字节直传 TOS。
async fn put_tos(
    http: &reqwest::Client,
    identity: &Identity,
    applied: &Applied,
    bytes: &[u8],
) -> Result<(), String> {
    let url = format!("https://{}/upload/v1/{}", applied.upload_host, applied.store_uri);
    let crc = crc32_hex(bytes);

    let request = http
        .post(&url)
        .header(reqwest::header::AUTHORIZATION, &applied.auth)
        .header("content-crc32", &crc)
        // 网页端发的是 localStorage 里的 flow_tea_user_id，也就是 identity 的 doubao_uid。
        .header("x-storage-u", identity.user_id())
        .header(reqwest::header::CONTENT_TYPE, "application/octet-stream")
        // 抓包里网页端真的发了 "undefined"（它自己没传文件名）。照抄，别自作聪明改。
        .header("content-disposition", "attachment; filename=\"undefined\"")
        .header(reqwest::header::REFERER, format!("{BASE}/"))
        .body(bytes.to_vec());

    if debug() {
        eprintln!(
            "[doubao-upload] TOS PUT {url} bytes={} crc32={crc}",
            bytes.len()
        );
        // 打出最终 headers：要看的是 content-length 还是 transfer-encoding: chunked。
        if let Some(cloned) = request.try_clone() {
            if let Ok(built) = cloned.build() {
                for (name, value) in built.headers().iter() {
                    eprintln!("  > {name}: {}", value.to_str().unwrap_or("?"));
                }
            }
        }
    }

    let response = request
        .send()
        .await
        .map_err(|error| format!("TOS 上传失败：{}", describe(&error)))?;

    let status = response.status();
    let headers = response.headers().clone();
    let text = response.text().await.unwrap_or_default();
    if debug() {
        eprintln!("[doubao-upload] TOS PUT => {status}");
        for (name, value) in headers.iter() {
            eprintln!("  {name}: {}", value.to_str().unwrap_or("?"));
        }
        if !text.is_empty() {
            let snippet: String = text.chars().take(400).collect();
            eprintln!("  body: {snippet}");
        }
    }
    if !status.is_success() {
        let snippet: String = text.chars().take(300).collect();
        return Err(format!("TOS 上传返回 {status}：{snippet}"));
    }

    // TOS 用 **HTTP 200** 携带业务结果，成功码是 **2000**（不是 0）：
    //   {"code":2000,"apiversion":"v1","message":"Success","data":{"crc32":"68fe9173"}}
    //   {"code":4007,"apiversion":"v1","message":"Mismatch CRC32",...}
    // 只看状态码就会把失败当成功，最后在 Commit 上表现成误导性的 2001（文件不存在）。
    if !text.trim().is_empty() {
        if let Ok(value) = serde_json::from_str::<Value>(&text) {
            if let Some(code) = value.get("code").and_then(Value::as_i64) {
                if code != 2000 && code != 0 {
                    let message = value.get("message").and_then(Value::as_str).unwrap_or("");
                    let client_hash = string_at(&value, &["data", "client_hash"]);
                    let server_hash = string_at(&value, &["data", "server_hash"]);
                    if client_hash.is_empty() && server_hash.is_empty() {
                        return Err(format!("TOS 上传被拒：code={code} {message}"));
                    }
                    return Err(format!(
                        "TOS 上传被拒：code={code} {message}（客户端 {client_hash} / 服务端 {server_hash}）"
                    ));
                }
            }
        }
    }

    Ok(())
}

/// 第 4 步：提交，拿到确认的 Uri（图片还能拿到宽高/格式）。
async fn commit(
    http: &reqwest::Client,
    prepared: &Prepared,
    applied: &Applied,
    kind: Kind,
) -> Result<Option<ImageMeta>, String> {
    let query: Vec<(String, String)> = vec![
        ("Action".into(), "CommitImageUpload".into()),
        ("Version".into(), "2018-08-01".into()),
        ("ServiceId".into(), prepared.service_id.clone()),
    ];
    let body = json!({ "SessionKey": applied.session_key }).to_string();
    let signed = sigv4_sign("POST", TOP_PATH, &query, &prepared.sts, Some(body.as_bytes()));

    let url = format!(
        "{BASE}{TOP_PATH}?{}",
        query
            .iter()
            .map(|(key, value)| format!("{}={}", quote(key), quote(value)))
            .collect::<Vec<_>>()
            .join("&")
    );
    let response = http
        .post(url)
        .header(reqwest::header::CONTENT_TYPE, "application/json")
        .header(reqwest::header::AUTHORIZATION, signed.authorization)
        .header("x-amz-date", signed.amz_date)
        .header("x-amz-security-token", &prepared.sts.session_token)
        .header("x-amz-content-sha256", signed.body_hash.unwrap_or_default())
        .header(reqwest::header::USER_AGENT, "Mozilla/5.0")
        .body(body)
        .send()
        .await
        .map_err(|error| format!("CommitImageUpload 请求失败：{}", describe(&error)))?;

    let status = response.status();
    let text = response.text().await.unwrap_or_default();
    if !status.is_success() {
        let snippet: String = text.chars().take(300).collect();
        return Err(format!("CommitImageUpload 返回 {status}：{snippet}"));
    }

    let value: Value = serde_json::from_str(&text)
        .map_err(|error| format!("CommitImageUpload 响应不是 JSON：{error}"))?;
    if let Some(error) = gateway_error(&text) {
        return Err(format!("CommitImageUpload 网关拒绝：{error}"));
    }

    // UriStatus 2000 = 成功。别的值说明服务端拒收了这个对象。
    let uri_status = json_at(&value, &["Result", "Results", "0", "UriStatus"]).and_then(Value::as_i64);
    if debug() {
        let snippet: String = text.chars().take(700).collect();
        eprintln!("[doubao-upload] Commit uri_status={uri_status:?} body={snippet}");
    }
    if let Some(code) = uri_status {
        if code != 2000 {
            return Err(format!("CommitImageUpload 拒收对象：UriStatus={code}"));
        }
    }

    if kind != Kind::Image {
        return Ok(None);
    }
    let plugin = json_at(&value, &["Result", "PluginResult", "0"]);
    let Some(plugin) = plugin else {
        return Ok(None);
    };
    Ok(Some(ImageMeta {
        width: plugin.get("ImageWidth").and_then(Value::as_i64).unwrap_or(0),
        height: plugin.get("ImageHeight").and_then(Value::as_i64).unwrap_or(0),
        format: plugin
            .get("ImageFormat")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string(),
    }))
}

/// 第 5 步：预处理，把 uri 与 identifier 交给服务端登记。
///
/// `pre_generate_id` 是回传的：第一条不带，响应给出，后续带上。
async fn pre_handle(
    http: &reqwest::Client,
    identity: &Identity,
    ms_token: &str,
    abogus: &mut Abogus,
    attachment: &Attachment,
    kind: Kind,
    store_uri: &str,
    identifier: &str,
    local_message_id: &str,
    pre_generate_id: Option<&str>,
) -> Result<Option<String>, String> {
    let mut file = json!({
        "file_name": attachment.name,
        "key": store_uri,
        "md5": md5_hex(&attachment.bytes),
        "file_type": kind.entity_type(),
        "image": { "key": store_uri },
        "size": attachment.bytes.len(),
    });
    let _ = &mut file;

    let mut content = json!({ "file": file });
    // 图片多一层顶层 image（抓包里 entity_content 同时有 file 和 image）。
    if kind == Kind::Image {
        content["image"] = json!({ "key": store_uri });
    }

    let mut body = json!({
        "uplink_entity": {
            "entity_type": kind.entity_type(),
            "entity_content": content,
            "identifier": identifier,
        },
        "bot_id": identity.bot_id(),
        "local_message_id": local_message_id,
    });
    if let Some(previous) = pre_generate_id {
        body["pre_generate_id"] = json!(previous);
    }

    let body_text = body.to_string();
    let query = identity.query_string(ms_token);
    let signature = abogus.sign(&query, &body_text);
    let url = format!("{BASE}{PRE_HANDLE_PATH}?{query}&a_bogus={}", quote(&signature));

    let response = http
        .post(url)
        .header(reqwest::header::CONTENT_TYPE, "application/json")
        .header(reqwest::header::USER_AGENT, identity.user_agent())
        .header(reqwest::header::REFERER, format!("{BASE}/chat/"))
        .header(reqwest::header::COOKIE, identity.cookie_header())
        .body(body_text)
        .send()
        .await
        .map_err(|error| format!("pre_handle 请求失败：{}", describe(&error)))?;

    let status = response.status();
    let text = response.text().await.unwrap_or_default();
    if !status.is_success() {
        let snippet: String = text.chars().take(300).collect();
        return Err(format!("pre_handle 返回 {status}：{snippet}"));
    }

    let value: Value = serde_json::from_str(&text)
        .map_err(|error| format!("pre_handle 响应不是 JSON：{error}"))?;
    if let Some(code) = value.get("code").and_then(Value::as_i64) {
        if code != 0 {
            return Err(format!(
                "pre_handle 业务失败：code={code} msg={}",
                string_at(&value, &["msg"])
            ));
        }
    }
    let next = string_at(&value, &["data", "pre_generate_id"]);
    Ok(if next.is_empty() { None } else { Some(next) })
}

fn random_uuid() -> String {
    uuid::Uuid::new_v4().to_string()
}

/// 跑完整条链路，返回每个附件的登记结果。
///
/// 传给服务端的处理顺序固定为「文档在前、图片在后」——不是为了好看，而是让同一条消息里的
/// `pre_generate_id` 传递关系稳定、可预测，便于复现问题。返回时再恢复成调用方给的顺序，
/// 这样 `attachment_block.attachments` 的次序与用户在界面上看到的次序一致。
pub async fn upload_all(
    identity: &Identity,
    ms_token: &str,
    abogus: &mut Abogus,
    attachments: &[Attachment],
) -> Result<UploadBatch, String> {
    if attachments.is_empty() {
        return Ok(UploadBatch::default());
    }
    let http = http_client()?;

    // 同一条消息的所有附件共享一个 local_message_id（抓包确认）。
    let local_message_id = random_uuid();
    let mut uploaded: Vec<(usize, Uploaded)> = Vec::new();
    let mut pre_generate_id: Option<String> = None;

    for kind in [Kind::Document, Kind::Image] {
        let group: Vec<(usize, &Attachment)> = attachments
            .iter()
            .enumerate()
            .filter(|(_, attachment)| attachment.kind() == kind)
            .collect();
        if group.is_empty() {
            continue;
        }

        // 一种类型一次 prepare_upload：两个文档共用同一套 STS。
        let prepared = prepare(&http, identity, ms_token, abogus, kind).await?;

        for (index, attachment) in group {
            let applied = apply(&http, &prepared, attachment).await?;
            put_tos(&http, identity, &applied, &attachment.bytes).await?;
            let image = commit(&http, &prepared, &applied, kind).await?;

            let identifier = random_uuid();
            let next = pre_handle(
                &http,
                identity,
                ms_token,
                abogus,
                attachment,
                kind,
                &applied.store_uri,
                &identifier,
                &local_message_id,
                pre_generate_id.as_deref(),
            )
            .await?;
            if next.is_some() {
                pre_generate_id = next;
            }

            uploaded.push((
                index,
                Uploaded {
                    kind,
                    name: attachment.name.clone(),
                    identifier,
                    store_uri: applied.store_uri,
                    size: attachment.bytes.len(),
                    image,
                },
            ));
        }
    }

    uploaded.sort_by_key(|(index, _)| *index);
    Ok(UploadBatch {
        local_message_id,
        items: uploaded.into_iter().map(|(_, item)| item).collect(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kinds_map_to_three_separate_numbering_schemes() {
        // 这三套编号是照抄抓包的，互相之间没有任何推导关系。
        assert_eq!(Kind::Document.resource_type(), 1);
        assert_eq!(Kind::Image.resource_type(), 2);

        assert_eq!(Kind::Document.entity_type(), 1);
        assert_eq!(Kind::Image.entity_type(), 2);

        assert_eq!(Kind::Image.attachment_type(), 1);
        assert_eq!(Kind::Document.attachment_type(), 3);
    }

    #[test]
    fn kind_is_decided_by_extension() {
        assert_eq!(Kind::from_name("a.png"), Kind::Image);
        assert_eq!(Kind::from_name("a.JPG"), Kind::Image);
        assert_eq!(Kind::from_name("a.webp"), Kind::Image);
        assert_eq!(Kind::from_name("a.txt"), Kind::Document);
        assert_eq!(Kind::from_name("a.cs"), Kind::Document);
        assert_eq!(Kind::from_name("noext"), Kind::Document);
    }

    #[test]
    fn crc32_matches_known_vectors() {
        // 抓包里 shot.png(68B) 的 content-crc32 是 710a3333。
        // 这里用标准向量锚住算法，真机值在集成测试里对。
        assert_eq!(crc32_hex(b""), "00000000");
        assert_eq!(crc32_hex(b"123456789"), "cbf43926");
    }

    #[test]
    fn md5_matches_known_vectors() {
        assert_eq!(md5_hex(b""), "d41d8cd98f00b204e9800998ecf8427e");
        assert_eq!(md5_hex(b"abc"), "900150983cd24fb0d6963f7d28e17f72");
    }

    #[test]
    fn sha256_matches_known_vectors() {
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    /// RFC 4231 的 HMAC-SHA256 测试向量，锚住手写实现。
    #[test]
    fn hmac_sha256_matches_rfc4231() {
        // case 1
        let out = hmac_sha256(&[0x0b; 20], b"Hi There");
        assert_eq!(
            hex(&out),
            "b0344c61d8db38535ca8afceaf0bf12b881dc200c9833da726e9376c2e32cff7"
        );

        // case 2
        let out = hmac_sha256(b"Jefe", b"what do ya want for nothing?");
        assert_eq!(
            hex(&out),
            "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843"
        );

        // 超长 key 会走先哈希的分支
        let out = hmac_sha256(&[0xaa; 131], b"Test Using Larger Than Block-Size Key - Hash Key First");
        assert_eq!(
            hex(&out),
            "60e431591ee0b67f0d8a26aacbf5b77f8e0bc6213728c5140546040f0ee37f54"
        );
    }

    #[test]
    fn utc_parts_round_trips_known_instants() {
        // 2026-11-30T13:31:30Z —— 抓包里 ApplyImageUpload 的 x-amz-date 就在这个时刻。
        let secs = 1_796_045_490;
        assert_eq!(utc_parts(secs), (2026, 11, 30, 13, 31, 30));
        assert_eq!(utc_parts(0), (1970, 1, 1, 0, 0, 0));
        // 闰日
        let leap = 1_709_164_800; // 2024-02-29T00:00:00Z
        assert_eq!(utc_parts(leap), (2024, 2, 29, 0, 0, 0));
    }

    #[test]
    fn random_token_is_ten_chars_of_the_expected_alphabet() {
        let token = random_token(10);
        assert_eq!(token.len(), 10);
        assert!(token
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit()));
        assert_ne!(token, random_token(10));
    }

    /// `StoreInfos` 是数组，`json_at` 必须能吃数字段——这里曾经踩过：
    /// 用 `Value::get("0")` 会静默返回 None，表现成「响应里没有 StoreUri」。
    #[test]
    fn json_path_walks_arrays_with_numeric_segments() {
        let value = serde_json::json!({
            "Result": {
                "UploadAddress": {
                    "StoreInfos": [{ "StoreUri": "tos-cn-i-x/a.png", "Auth": "A" }],
                    "UploadHosts": ["tos-lf-x.snssdk.com"],
                    "SessionKey": "S"
                }
            }
        });
        assert_eq!(
            string_at(&value, &["Result", "UploadAddress", "StoreInfos", "0", "StoreUri"]),
            "tos-cn-i-x/a.png"
        );
        assert_eq!(
            string_at(&value, &["Result", "UploadAddress", "UploadHosts", "0"]),
            "tos-lf-x.snssdk.com"
        );
        // 越界要返回空串而不是 panic
        assert_eq!(
            string_at(&value, &["Result", "UploadAddress", "StoreInfos", "9", "StoreUri"]),
            ""
        );
    }

    #[test]
    fn gateway_error_reads_the_error_envelope() {
        let body = r#"{"ResponseMetadata":{"RequestId":"R","Error":{"CodeN":100010,"Code":"SignatureDoesNotMatch","Message":"bad sig"}}}"#;
        assert_eq!(
            gateway_error(body).as_deref(),
            Some("SignatureDoesNotMatch(100010) bad sig")
        );
        assert!(gateway_error(r#"{"Result":{}}"#).is_none());
        assert!(gateway_error("not json").is_none());
    }

    /// SigV4 的形状：GET 不签 content-sha256，POST 签。抓包里两者 SignedHeaders 不同。
    #[test]
    fn sigv4_signed_headers_differ_between_get_and_post() {
        let sts = Sts {
            access_key: "AK".into(),
            secret_key: "SK".into(),
            session_token: "TOKEN".into(),
        };
        let query = vec![("Action".to_string(), "ApplyImageUpload".to_string())];

        let get = sigv4_sign("GET", "/top/v1", &query, &sts, None);
        assert!(get.authorization.contains("SignedHeaders=x-amz-date;x-amz-security-token"));
        assert!(get.authorization.contains("Credential=AK/"));
        assert!(get.authorization.contains("/cn-north-1/imagex/aws4_request"));
        assert!(get.body_hash.is_none());

        let post = sigv4_sign("POST", "/top/v1", &query, &sts, Some(b"{}"));
        assert!(post
            .authorization
            .contains("SignedHeaders=x-amz-content-sha256;x-amz-date;x-amz-security-token"));
        assert_eq!(
            post.body_hash.as_deref(),
            Some(sha256_hex(b"{}").as_str()),
            "POST 的 x-amz-content-sha256 必须是 body 的 sha256"
        );
    }

    #[test]
    fn empty_attachments_short_circuit_without_network() {
        let identity = Identity::load(&{
            let path = std::env::temp_dir().join("nibchat-upload-empty-identity.json");
            std::fs::write(
                &path,
                r#"{"cookies":{"sessionid":"x"},"device":{"user_agent":"UA"},"user":{"bot_id":"b","doubao_uid":"u"}}"#,
            )
            .ok();
            path
        });
        // 没有 identity 文件时只验证「空列表不报错」这条契约由调用方兜住。
        if let Ok(identity) = identity {
            let mut abogus = Abogus::new(identity.user_agent());
            let batch = tauri::async_runtime::block_on(upload_all(
                &identity,
                "token",
                &mut abogus,
                &[],
            ))
            .expect("空列表不该发起任何请求");
            assert!(batch.is_empty());
            assert!(batch.local_message_id.is_empty());
        }
    }

    // ------------------------------------------------------------ 真机集成测试
    //
    // 单测只能锚住加密原语；SigV4 的 canonical 规则是否与服务端一致、TOS 的
    // content-crc32/x-storage-u 是否被接受，只有真机请求能证明。
    // 运行：cargo test --bin nibchat doubao_live_upload -- --ignored --nocapture

    fn live_identity() -> Identity {
        let path = std::env::var("NIBCHAT_DOUBAO_IDENTITY")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|_| {
                let home = std::env::var("USERPROFILE")
                    .or_else(|_| std::env::var("HOME"))
                    .unwrap_or_default();
                std::path::PathBuf::from(home)
                    .join("NibChat")
                    .join(super::super::identity::FILE_NAME)
            });
        Identity::load(&path).expect("登录态应能读取")
    }

    /// 1x1 的透明 PNG，68 字节——和抓包时用的那只 shot.png 同一份。
    fn tiny_png() -> Vec<u8> {
        use base64::Engine;
        base64::engine::general_purpose::STANDARD
            .decode("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=")
            .expect("内置 PNG 应能解码")
    }

    #[test]
    #[ignore]
    fn doubao_live_upload_png() {
        let identity = live_identity();
        assert!(identity.is_logged_in(), "登录态里没有 sessionid");
        let token = identity.ms_token();
        assert!(!token.is_empty(), "登录态里没有 msToken");

        let mut abogus = Abogus::new(identity.user_agent());
        let bytes = tiny_png();
        let attachments = vec![Attachment {
            name: "shot.png".into(),
            bytes: bytes.clone(),
        }];

        let batch = tauri::async_runtime::block_on(upload_all(
            &identity,
            &token,
            &mut abogus,
            &attachments,
        ))
        .expect("图片上传应成功");

        println!("--- 上传结果 (local_message_id={}) ---", batch.local_message_id);
        for item in &batch.items {
            println!(
                "{} kind={:?} uri={} identifier={} size={} image={:?}",
                item.name, item.kind, item.store_uri, item.identifier, item.size, item.image
            );
        }

        assert_eq!(batch.items.len(), 1);
        // 附件消息要复用这个 id，所以它必须非空。
        assert!(!batch.local_message_id.is_empty());
        assert!(batch.items[0].store_uri.starts_with("tos-cn-i-"), "StoreUri 形状不对");
        assert!(!batch.items[0].identifier.is_empty());
        assert_eq!(batch.items[0].kind, Kind::Image);
        assert!(batch.items[0].image.is_some(), "图片应带回宽高");
    }

    /// 对照实验：同一份字节、同一个 URL/Auth/crc，改用 curl 发一次。
    ///
    /// 用来把「我的 CRC 算错」和「reqwest 发错」分开——如果 curl 成功而 reqwest 失败，
    /// 问题就在传输层；如果 curl 也失败，问题在字节或 CRC。
    /// 本地回环：让 reqwest 把 body 发给一个自己起的 socket，逐字节对照。
    /// 不联网、不依赖账号，用来判断 reqwest 到底有没有把字节原样发出去。
    #[test]
    fn reqwest_sends_the_body_verbatim() {
        use std::io::{Read, Write};
        use std::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        let addr = listener.local_addr().expect("addr");

        let payload: Vec<u8> = (0..2_000_000usize).map(|i| (i % 251) as u8).collect();
        let expected = payload.clone();

        let handle = std::thread::spawn(move || {
            let (mut socket, _) = listener.accept().expect("accept");
            let mut buf: Vec<u8> = Vec::new();
            let mut chunk = [0u8; 65536];
            loop {
                let read = socket.read(&mut chunk).expect("read");
                if read == 0 {
                    break;
                }
                buf.extend_from_slice(&chunk[..read]);

                let Some(end) = buf.windows(4).position(|w| w == b"\r\n\r\n").map(|p| p + 4) else {
                    continue;
                };
                let head = String::from_utf8_lossy(&buf[..end]).to_ascii_lowercase();
                if let Some(len) = head
                    .lines()
                    .find_map(|line| line.strip_prefix("content-length:"))
                    .and_then(|value| value.trim().parse::<usize>().ok())
                {
                    if buf.len() >= end + len {
                        break;
                    }
                } else if head.contains("transfer-encoding: chunked") {
                    // chunked 的话没有长度可用，读到对端关闭为止
                    continue;
                }
            }
            let end = buf
                .windows(4)
                .position(|w| w == b"\r\n\r\n")
                .map(|p| p + 4)
                .unwrap_or(buf.len());
            let head = String::from_utf8_lossy(&buf[..end]).to_string();
            let body = buf[end..].to_vec();
            let _ = socket.write_all(
                b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok",
            );
            (head, body)
        });

        let client = http_client().expect("client");
        let url = format!("http://{addr}/upload/v1/test");
        // 显式建 runtime：tauri::async_runtime::block_on 在这个测试里没有 tokio context。
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("tokio runtime");
        let _ = runtime.block_on(async {
            client
                .post(url)
                .header(reqwest::header::CONTENT_TYPE, "application/octet-stream")
                .body(expected.clone())
                .send()
                .await
        });

        let (head, body) = handle.join().expect("join");
        println!("--- 请求头 ---\n{head}");
        println!("预期 body={} 实际 body={}", expected.len(), body.len());

        assert_eq!(
            body.len(),
            expected.len(),
            "reqwest 发出去的 body 长度与预期不符"
        );
        assert!(body == expected, "reqwest 发出去的字节与预期不同");
    }

    #[test]
    #[ignore]
    fn doubao_live_curl_put_control() {
        let identity = live_identity();
        let token = identity.ms_token();
        let mut abogus = Abogus::new(identity.user_agent());
        let http = http_client().expect("client");

        let size = 2 * 1024 * 1024;
        let mut bytes = b"%PDF-1.4\n1 0 obj<</Type/Catalog>>endobj\n".to_vec();
        bytes.resize(size, b'C');
        bytes.extend_from_slice(b"\ntrailer<</Root 1 0 R>>\n%%EOF\n");

        let attachment = Attachment {
            name: "curlprobe.pdf".into(),
            bytes: bytes.clone(),
        };

        // 每次都重新 prepare+apply：Auth 与 StoreUri 绑定，不能复用上一次的。
        let path = std::env::temp_dir().join("nibchat-curl-probe.pdf");
        std::fs::write(&path, &bytes).expect("写临时文件");
        let crc = crc32_hex(&bytes);

        println!("size={} crc={crc}", bytes.len());

        // 同一个 URL/Auth/字节，分别用 curl 的默认(ALPN)、强制 h1、强制 h2 各发一次。
        // 目的：把「HTTP 版本」这个变量单独拎出来。
        for (label, extra) in [
            ("default", vec![]),
            ("http1.1", vec!["--http1.1"]),
            ("http2", vec!["--http2"]),
        ] {
            let prepared = tauri::async_runtime::block_on(prepare(
                &http,
                &identity,
                &token,
                &mut abogus,
                Kind::Document,
            ))
            .expect("prepare");
            let applied = tauri::async_runtime::block_on(apply(&http, &prepared, &attachment))
                .expect("apply");
            let url = format!(
                "https://{}/upload/v1/{}",
                applied.upload_host, applied.store_uri
            );

            let mut command = std::process::Command::new("curl");
            command.arg("-sS").arg("-X").arg("POST").arg(&url);
            for flag in &extra {
                command.arg(flag);
            }
            let output = command
                .arg("-H")
                .arg(format!("authorization: {}", applied.auth))
                .arg("-H")
                .arg(format!("content-crc32: {crc}"))
                .arg("-H")
                .arg(format!("x-storage-u: {}", identity.user_id()))
                .arg("-H")
                .arg("content-type: application/octet-stream")
                .arg("-H")
                .arg("content-disposition: attachment; filename=\"undefined\"")
                .arg("-H")
                .arg("referer: https://www.doubao.com/")
                .arg("--data-binary")
                .arg(format!("@{}", path.display()))
                .output()
                .expect("运行 curl");

            println!(
                "[{label}] exit={:?} out={}",
                output.status.code(),
                String::from_utf8_lossy(&output.stdout).trim()
            );
            if !output.stderr.is_empty() {
                println!("[{label}] err={}", String::from_utf8_lossy(&output.stderr).trim());
            }
        }
    }

    #[test]
    #[ignore]
    fn doubao_live_upload_pdf_sizes() {
        let identity = live_identity();
        let token = identity.ms_token();
        let mut abogus = Abogus::new(identity.user_agent());

        // 用户报的失败是 PDF，而且报错落在 TOS PUT。用不同体积复现：
        // 如果小文件过、大文件挂，就是超时/写 body 的问题，而不是协议或鉴权。
        for mb in [0.05_f64, 0.5, 1.0, 2.0] {
            let size = (mb * 1024.0 * 1024.0) as usize;
            let mut bytes = b"%PDF-1.4\n1 0 obj<</Type/Catalog>>endobj\n".to_vec();
            bytes.resize(size.max(2048), b'A');
            bytes.extend_from_slice(b"\ntrailer<</Root 1 0 R>>\n%%EOF\n");

            let label = format!("{mb}MB");
            let attachments = vec![Attachment {
                name: format!("probe-{label}.pdf"),
                bytes: bytes.clone(),
            }];

            let started = std::time::Instant::now();
            let result = tauri::async_runtime::block_on(upload_all(
                &identity,
                &token,
                &mut abogus,
                &attachments,
            ));
            let elapsed = started.elapsed();
            match result {
                Ok(batch) => println!(
                    "[{label}] 成功 {:?} bytes={} uri={}",
                    elapsed, batch.items[0].size, batch.items[0].store_uri
                ),
                Err(error) => println!("[{label}] 失败 {:?}：{error}", elapsed),
            }
        }
    }

    #[test]
    #[ignore]
    fn doubao_live_upload_documents() {
        let identity = live_identity();
        assert!(identity.is_logged_in());
        let token = identity.ms_token();

        let mut abogus = Abogus::new(identity.user_agent());
        // 两个文档一起传：验证「一次 prepare_upload 服务两个文件」这条分组规则。
        let attachments = vec![
            Attachment {
                name: "notes.txt".into(),
                bytes: b"hello attachment test".to_vec(),
            },
            Attachment {
                name: "data.csv".into(),
                bytes: b"name,qty\nalpha,1\nbeta,2\n".to_vec(),
            },
        ];

        let batch = tauri::async_runtime::block_on(upload_all(
            &identity,
            &token,
            &mut abogus,
            &attachments,
        ))
        .expect("文档上传应成功");

        println!("--- 上传结果 (local_message_id={}) ---", batch.local_message_id);
        for item in &batch.items {
            println!(
                "{} kind={:?} uri={} identifier={} size={}",
                item.name, item.kind, item.store_uri, item.identifier, item.size
            );
        }

        assert_eq!(batch.items.len(), 2);
        assert!(!batch.local_message_id.is_empty());
        assert!(batch.items.iter().all(|item| item.kind == Kind::Document));
        assert!(batch.items.iter().all(|item| item.image.is_none()));
        assert!(
            batch.items.iter().all(|item| item.store_uri.starts_with("tos-cn-i-ik7evvg4ik/")),
            "文档应落在 ik7evvg4ik 这个 service 下"
        );
        // identifier 必须各不相同，否则服务端会把它们当成同一个文件。
        assert_ne!(batch.items[0].identifier, batch.items[1].identifier);
        // 返回顺序要跟着传入顺序，而不是被分组重排过。
        assert_eq!(batch.items[0].name, "notes.txt");
        assert_eq!(batch.items[1].name, "data.csv");
    }
}
