//! NibChat 官方账号：登录后使用官方知识库（RAG）的存储与查询。
//!
//! 登录态（token 与用户信息）只写在本机的 `account.json`；
//! 大模型 API 密钥等敏感信息仍由 `models.json` 单独保存在本机，不会上传。

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::path::PathBuf;
use std::time::Duration;
use tauri::AppHandle;

const DEFAULT_SERVER: &str = "https://64adf6e696a5.eicp.fun";
const LEGACY_SERVERS: [&str; 3] = [
    "http://104.208.88.161:8080",
    "https://4b2deaa8ace5.eicp.fun",
    "https://5cb3dd41ee50.eicp.fun",
];
const ACCOUNT_FILE: &str = "account.json";
const REMEMBERED_FILE: &str = "remembered-login.json";
const REQUEST_TIMEOUT_SECS: u64 = 20;
const CONNECT_TIMEOUT_SECS: u64 = 8;

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct StoredAccount {
    server: String,
    token: String,
    user_id: i64,
    username: String,
    email: String,
    created_at: String,
    expires_at: String,
}

#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountState {
    pub server: String,
    pub logged_in: bool,
    pub user_id: i64,
    pub username: String,
    pub email: String,
    pub created_at: String,
    pub expires_at: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub problem: Option<String>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct RememberedAccount {
    pub email: String,
    pub password: String,
    #[serde(default)]
    pub remember: bool,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct SavedLogin {
    email: String,
    password: String,
    remember: bool,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct SavedAccounts {
    #[serde(alias = "username")]
    email: String,
    password: String,
    remember: bool,
    #[serde(default)]
    accounts: Vec<SavedLogin>,
}

fn account_path(app: &AppHandle) -> Result<PathBuf, String> {
    crate::app::paths::config_dir(app).map(|dir| dir.join(ACCOUNT_FILE))
}

fn remembered_path(app: &AppHandle) -> Result<PathBuf, String> {
    crate::app::paths::config_dir(app).map(|dir| dir.join(REMEMBERED_FILE))
}

fn read_saved_accounts(app: &AppHandle) -> SavedAccounts {
    let mut raw = remembered_path(app)
        .ok()
        .and_then(|path| crate::app::paths::read_json::<SavedAccounts>(&path))
        .unwrap_or_default();
    if !raw.email.trim().is_empty() {
        let login = SavedLogin {
            email: raw.email.trim().to_string(),
            password: raw.password.clone(),
            remember: raw.remember,
        };
        let exists = raw
            .accounts
            .iter()
            .any(|item| item.email.eq_ignore_ascii_case(&login.email));
        if !exists {
            raw.accounts.push(login);
        }
    }
    raw.accounts
        .retain(|item| !item.email.trim().is_empty() && !item.password.is_empty());
    raw
}

fn write_saved_accounts(app: &AppHandle, accounts: &[SavedLogin]) {
    let Ok(path) = remembered_path(app) else {
        return;
    };
    let Some(last) = accounts.last() else {
        let _ = std::fs::remove_file(&path);
        return;
    };
    let payload = SavedAccounts {
        email: last.email.clone(),
        password: last.password.clone(),
        remember: last.remember,
        accounts: accounts.to_vec(),
    };
    if let Some(directory) = path.parent() {
        let _ = std::fs::create_dir_all(directory);
    }
    if let Ok(bytes) = serde_json::to_vec_pretty(&payload) {
        let _ = std::fs::write(path, bytes);
    }
}

fn public_accounts(app: &AppHandle) -> Vec<RememberedAccount> {
    read_saved_accounts(app)
        .accounts
        .into_iter()
        .map(|item| RememberedAccount {
            email: item.email,
            password: item.password,
            remember: item.remember,
        })
        .collect()
}

fn default_server() -> String {
    std::env::var("NIBCHAT_SERVER_URL")
        .ok()
        .map(|value| value.trim().trim_end_matches('/').to_string())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| DEFAULT_SERVER.to_string())
}

fn load_stored(app: &AppHandle) -> StoredAccount {
    let mut stored = account_path(app)
        .ok()
        .and_then(|path| crate::app::paths::read_json::<StoredAccount>(&path))
        .unwrap_or_default();
    if stored.server.trim().is_empty() {
        stored.server = default_server();
    } else {
        stored.server = stored.server.trim().trim_end_matches('/').to_string();
        if LEGACY_SERVERS.contains(&stored.server.as_str())
            && !LEGACY_SERVERS.contains(&default_server().as_str())
        {
            stored.server = default_server();
        }
    }
    stored
}

fn save_stored(app: &AppHandle, stored: &StoredAccount) -> Result<(), String> {
    let path = account_path(app)?;
    if let Some(directory) = path.parent() {
        std::fs::create_dir_all(directory).map_err(|error| error.to_string())?;
    }
    let bytes = serde_json::to_vec_pretty(stored).map_err(|error| error.to_string())?;
    std::fs::write(path, bytes).map_err(|error| error.to_string())
}

fn clear_stored(app: &AppHandle) {
    if let Ok(path) = account_path(app) {
        match std::fs::remove_file(path) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => {}
        }
    }
}

fn state_from(stored: &StoredAccount, problem: Option<String>) -> AccountState {
    AccountState {
        server: stored.server.clone(),
        logged_in: !stored.token.trim().is_empty(),
        user_id: stored.user_id,
        username: stored.username.clone(),
        email: stored.email.clone(),
        created_at: stored.created_at.clone(),
        expires_at: stored.expires_at.clone(),
        problem,
    }
}

fn http_client() -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(CONNECT_TIMEOUT_SECS))
        .timeout(Duration::from_secs(REQUEST_TIMEOUT_SECS))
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

struct ApiReply {
    status: u16,
    body: Value,
    retry_after: Option<u64>,
}

async fn read_reply(response: reqwest::Response) -> Result<ApiReply, String> {
    let status = response.status().as_u16();
    let header_retry = response
        .headers()
        .get("retry-after")
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.trim().parse::<u64>().ok());
    let text = response
        .text()
        .await
        .map_err(|error| format!("读取服务器响应失败：{error}"))?;
    let body = serde_json::from_str(&text).unwrap_or(Value::Null);
    let retry_after = header_retry.or_else(|| {
        body.get("retry_after_seconds")
            .and_then(Value::as_u64)
            .filter(|value| *value > 0)
    });
    Ok(ApiReply {
        status,
        body,
        retry_after,
    })
}

async fn post_json(
    client: &reqwest::Client,
    url: &str,
    body: Value,
    token: Option<&str>,
) -> Result<ApiReply, String> {
    let mut request = client.post(url).json(&body);
    if let Some(token) = token {
        request = request.bearer_auth(token);
    }
    let response = request.send().await.map_err(network_error)?;
    read_reply(response).await
}

fn raw_error(reply: &ApiReply) -> &str {
    reply
        .body
        .get("error")
        .and_then(Value::as_str)
        .unwrap_or("")
}

fn classify_failure(reply: &ApiReply, password_field: &'static str) -> (&'static str, String) {
    let raw = raw_error(reply);
    let (field, message): (&'static str, String) = match raw {
        "invalid email or password" | "invalid username or password" => {
            ("password", "邮箱或密码错误".to_string())
        }
        "old password is incorrect" => ("old_password", "当前密码不正确".to_string()),
        "account not found" => ("email", "账号不存在".to_string()),
        "username already exists" => ("username", "用户名已被占用".to_string()),
        "email already exists" => ("email", "邮箱已被注册".to_string()),
        "verification code expired or not found" => ("code", "验证码已过期或不存在，请重新获取".to_string()),
        "verification code is incorrect" => ("code", "验证码不正确".to_string()),
        "too many incorrect attempts" => ("code", "验证码错误次数过多，请重新获取".to_string()),
        "verification code requested too frequently" => {
            if reply.body.get("hourly_limit").and_then(Value::as_bool) == Some(true) {
                ("general", "该邮箱本小时验证码发送次数已达上限，请稍后再试".to_string())
            } else {
                ("general", "验证码发送过于频繁，请稍后再试".to_string())
            }
        }
        "too many failed attempts" => ("password", "登录失败次数过多，请稍后再试".to_string()),
        "missing or invalid Authorization header" | "invalid or expired token" => {
            ("general", "登录已失效，请重新登录".to_string())
        }
        "internal server error" => ("general", "服务器内部错误，请稍后再试".to_string()),
        "invalid JSON body" => ("general", "请求格式错误".to_string()),
        other => match other.strip_prefix("invalid input: ") {
            Some("username must be 3-32 characters of letters, digits or underscore") => (
                "username",
                "用户名需为 3–32 位字母、数字或下划线".to_string(),
            ),
            Some("invalid email address") => ("email", "邮箱格式不正确".to_string()),
            Some("password must be at least 8 characters") => {
                (password_field, "密码至少 8 位".to_string())
            }
            Some("password must be at most 72 bytes") => {
                (password_field, "密码过长（最多 72 字节）".to_string())
            }
            Some(message) if !message.is_empty() => ("general", message.to_string()),
            _ if !other.is_empty() => ("general", other.to_string()),
            _ if reply.status == 401 => ("general", "登录已失效，请重新登录".to_string()),
            _ if reply.status == 429 => ("general", "请求过于频繁，请稍后再试".to_string()),
            _ => ("general", format!("服务器返回错误（HTTP {}）", reply.status)),
        },
    };
    let retry_after = reply.retry_after.or_else(|| {
        reply
            .body
            .get("retry_after_seconds")
            .and_then(Value::as_u64)
            .filter(|value| *value > 0)
    });
    let message = match retry_after {
        Some(seconds) => format!("{message}（{seconds} 秒后可重试）"),
        None => message,
    };
    (field, message)
}

fn describe_failure(reply: &ApiReply) -> String {
    classify_failure(reply, "password").1
}

fn failure_for(reply: &ApiReply, password_field: &'static str) -> String {
    let (field, message) = classify_failure(reply, password_field);
    format!("{field}|{message}")
}

fn is_token_expired(reply: &ApiReply) -> bool {
    matches!(
        raw_error(reply),
        "missing or invalid Authorization header" | "invalid or expired token"
    )
}

fn ok_reply(reply: &ApiReply) -> bool {
    (200..300).contains(&reply.status)
}

fn decode_auth(stored: &StoredAccount, body: &Value) -> Result<StoredAccount, String> {
    let token = body
        .get("token")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();
    let user = body.get("user").cloned().unwrap_or(Value::Null);
    if token.is_empty() || !user.is_object() {
        return Err("服务器返回的登录数据不完整".into());
    }
    Ok(StoredAccount {
        server: stored.server.clone(),
        token,
        user_id: user.get("id").and_then(Value::as_i64).unwrap_or(0),
        username: user
            .get("username")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string(),
        email: user
            .get("email")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string(),
        created_at: user
            .get("created_at")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string(),
        expires_at: body
            .get("expires_at")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string(),
    })
}

#[tauri::command]
pub fn get_remembered_accounts(app: AppHandle) -> Vec<RememberedAccount> {
    public_accounts(&app)
}

#[tauri::command]
pub fn record_account(app: AppHandle, email: String) -> Result<Vec<RememberedAccount>, String> {
    let email = email.trim().to_string();
    if email.is_empty() {
        return Err("邮箱不能为空".into());
    }
    let mut accounts = read_saved_accounts(&app).accounts;
    let existing = accounts
        .iter_mut()
        .find(|item| item.email.eq_ignore_ascii_case(&email));
    match existing {
        Some(item) => {
            item.email = email;
            item.remember = false;
            item.password.clear();
        }
        None => accounts.push(SavedLogin {
            email,
            password: String::new(),
            remember: false,
        }),
    }
    write_saved_accounts(&app, &accounts);
    Ok(public_accounts(&app))
}

#[tauri::command]
pub fn remember_account(
    app: AppHandle,
    email: String,
    password: String,
) -> Result<Vec<RememberedAccount>, String> {
    let email = email.trim().to_string();
    if email.is_empty() || password.is_empty() {
        return Err("账号和密码不能为空".into());
    }
    let mut accounts = read_saved_accounts(&app).accounts;
    accounts.retain(|item| !item.email.eq_ignore_ascii_case(&email));
    accounts.push(SavedLogin {
        email,
        password,
        remember: true,
    });
    write_saved_accounts(&app, &accounts);
    Ok(public_accounts(&app))
}

#[tauri::command]
pub fn forget_account(app: AppHandle, email: String) -> Result<Vec<RememberedAccount>, String> {
    let email = email.trim().to_string();
    let mut accounts = read_saved_accounts(&app).accounts;
    accounts.retain(|item| !item.email.eq_ignore_ascii_case(&email));
    write_saved_accounts(&app, &accounts);
    Ok(public_accounts(&app))
}

#[tauri::command]
pub fn get_remembered_login(app: AppHandle) -> RememberedAccount {
    public_accounts(&app)
        .into_iter()
        .filter(|item| item.remember && !item.password.is_empty())
        .last()
        .unwrap_or_default()
}

pub(crate) fn session(app: &AppHandle) -> Result<(String, String), String> {
    let stored = load_stored(app);
    if stored.token.trim().is_empty() {
        return Err("请先登录 NibChat 官方账号".into());
    }
    Ok((stored.server, stored.token))
}

pub(crate) fn logged_in(app: &AppHandle) -> bool {
    !load_stored(app).token.trim().is_empty()
}

pub(crate) fn server_base(app: &AppHandle) -> String {
    load_stored(app).server
}

pub(crate) fn invalidate(app: &AppHandle) {
    clear_stored(app);
}

#[tauri::command]
pub fn get_account_state(app: AppHandle) -> AccountState {
    let stored = load_stored(&app);
    state_from(&stored, None)
}

#[tauri::command]
pub async fn account_refresh(app: AppHandle) -> Result<AccountState, String> {
    let stored = load_stored(&app);
    if stored.token.trim().is_empty() {
        return Ok(state_from(&stored, None));
    }
    let client = http_client()?;
    let url = format!("{}/api/auth/me", stored.server);
    let response = client
        .get(&url)
        .bearer_auth(&stored.token)
        .send()
        .await
        .map_err(network_error)?;
    let reply = read_reply(response).await?;
    if !ok_reply(&reply) {
        if reply.status == 401 {
            clear_stored(&app);
            let cleared = StoredAccount {
                server: stored.server.clone(),
                ..Default::default()
            };
            return Ok(state_from(&cleared, Some("登录已过期，请重新登录".into())));
        }
        return Ok(state_from(&stored, Some(describe_failure(&reply))));
    }
    let user = reply.body.get("user").cloned().unwrap_or(Value::Null);
    if !user.is_object() {
        return Ok(state_from(&stored, Some("服务器返回的用户信息不完整".into())));
    }
    let mut next = stored.clone();
    next.user_id = user.get("id").and_then(Value::as_i64).unwrap_or(next.user_id);
    if let Some(username) = user.get("username").and_then(Value::as_str) {
        next.username = username.to_string();
    }
    if let Some(email) = user.get("email").and_then(Value::as_str) {
        next.email = email.to_string();
    }
    if let Some(created_at) = user.get("created_at").and_then(Value::as_str) {
        next.created_at = created_at.to_string();
    }
    if let Some(expires_at) = reply.body.get("expires_at").and_then(Value::as_str) {
        next.expires_at = expires_at.to_string();
    }
    let _ = save_stored(&app, &next);
    crate::feature::chat_recall::kick_flush(&app);
    Ok(state_from(&next, None))
}

#[tauri::command]
pub async fn account_login(
    app: AppHandle,
    username: String,
    password: String,
) -> Result<AccountState, String> {
    let username = username.trim().to_string();
    if username.is_empty() {
        return Err("username|请输入用户名或邮箱".into());
    }
    if password.is_empty() {
        return Err("password|请输入密码".into());
    }
    let stored = load_stored(&app);
    let client = http_client()?;
    let reply = post_json(
        &client,
        &format!("{}/api/auth/login", stored.server),
        json!({ "email": username, "password": password }),
        None,
    )
    .await?;
    if !ok_reply(&reply) {
        return Err(failure_for(&reply, "password"));
    }
    let next = decode_auth(&stored, &reply.body)?;
    save_stored(&app, &next)?;
    crate::feature::chat_recall::kick_flush(&app);
    Ok(state_from(&next, None))
}

#[tauri::command]
pub async fn account_register_request_code(
    app: AppHandle,
    username: String,
    email: String,
    password: String,
) -> Result<Value, String> {
    let username = username.trim().to_string();
    let email = email.trim().to_string();
    if email.is_empty() {
        return Err("email|请填写邮箱".into());
    }
    if password.is_empty() {
        return Err("password|请填写密码".into());
    }
    let stored = load_stored(&app);
    let client = http_client()?;
    let mut body = json!({ "email": email, "password": password });
    if !username.is_empty() {
        body["username"] = json!(username);
    }
    let reply = post_json(
        &client,
        &format!("{}/api/auth/register/request-code", stored.server),
        body,
        None,
    )
    .await?;
    if !ok_reply(&reply) {
        return Err(failure_for(&reply, "password"));
    }
    let expires_in = reply
        .body
        .get("expires_in")
        .and_then(Value::as_u64)
        .unwrap_or(600);
    Ok(json!({ "expiresIn": expires_in }))
}

#[tauri::command]
pub async fn account_register_verify(
    app: AppHandle,
    email: String,
    code: String,
) -> Result<AccountState, String> {
    let email = email.trim().to_string();
    let code = code.trim().to_string();
    if email.is_empty() {
        return Err("email|请填写邮箱".into());
    }
    if code.is_empty() {
        return Err("code|请输入验证码".into());
    }
    let stored = load_stored(&app);
    let client = http_client()?;
    let reply = post_json(
        &client,
        &format!("{}/api/auth/register/verify", stored.server),
        json!({ "email": email, "code": code }),
        None,
    )
    .await?;
    if !ok_reply(&reply) {
        return Err(failure_for(&reply, "password"));
    }
    let next = decode_auth(&stored, &reply.body)?;
    save_stored(&app, &next)?;
    crate::feature::chat_recall::kick_flush(&app);
    Ok(state_from(&next, None))
}

#[tauri::command]
pub async fn account_change_password(
    app: AppHandle,
    old_password: String,
    new_password: String,
) -> Result<AccountState, String> {
    if old_password.is_empty() {
        return Err("old_password|请输入当前密码".into());
    }
    if new_password.is_empty() {
        return Err("new_password|请输入新密码".into());
    }
    let stored = load_stored(&app);
    if stored.token.trim().is_empty() {
        return Err("general|请先登录".into());
    }
    let client = http_client()?;
    let reply = post_json(
        &client,
        &format!("{}/api/auth/change-password", stored.server),
        json!({ "old_password": old_password, "new_password": new_password }),
        Some(&stored.token),
    )
    .await?;
    if !ok_reply(&reply) {
        if reply.status == 401 && is_token_expired(&reply) {
            clear_stored(&app);
        }
        return Err(failure_for(&reply, "new_password"));
    }
    let token = reply
        .body
        .get("token")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();
    if token.is_empty() {
        return Err("服务器返回的新登录数据不完整".into());
    }
    let mut next = stored.clone();
    next.token = token;
    if let Some(expires_at) = reply.body.get("expires_at").and_then(Value::as_str) {
        next.expires_at = expires_at.to_string();
    }
    save_stored(&app, &next)?;
    Ok(state_from(&next, None))
}

#[tauri::command]
pub async fn account_change_username(
    app: AppHandle,
    username: String,
) -> Result<AccountState, String> {
    let username = username.trim().to_string();
    if username.is_empty() {
        return Err("username|请输入新用户名".into());
    }
    let stored = load_stored(&app);
    if stored.token.trim().is_empty() {
        return Err("general|请先登录".into());
    }
    let client = http_client()?;
    let reply = post_json(
        &client,
        &format!("{}/api/auth/change-username", stored.server),
        json!({ "username": username }),
        Some(&stored.token),
    )
    .await?;
    if !ok_reply(&reply) {
        if reply.status == 401 && is_token_expired(&reply) {
            clear_stored(&app);
        }
        return Err(failure_for(&reply, "username"));
    }
    let user = reply.body.get("user").cloned().unwrap_or(Value::Null);
    let mut next = stored.clone();
    if let Some(name) = user.get("username").and_then(Value::as_str) {
        if !name.trim().is_empty() {
            next.username = name.to_string();
        }
    }
    if next.username == stored.username {
        next.username = username;
    }
    if let Some(email) = user.get("email").and_then(Value::as_str) {
        next.email = email.to_string();
    }
    save_stored(&app, &next)?;
    Ok(state_from(&next, None))
}

#[tauri::command]
pub async fn account_reset_password_request_code(
    app: AppHandle,
    email: String,
) -> Result<Value, String> {
    let email = email.trim().to_string();
    if email.is_empty() {
        return Err("email|请输入注册邮箱".into());
    }
    let stored = load_stored(&app);
    let client = http_client()?;
    let reply = post_json(
        &client,
        &format!("{}/api/auth/password-reset/request-code", stored.server),
        json!({ "email": email }),
        None,
    )
    .await?;
    if !ok_reply(&reply) {
        return Err(failure_for(&reply, "password"));
    }
    let expires_in = reply
        .body
        .get("expires_in")
        .and_then(Value::as_u64)
        .unwrap_or(600);
    Ok(json!({ "expiresIn": expires_in }))
}

#[tauri::command]
pub async fn account_reset_password_verify(
    app: AppHandle,
    email: String,
    code: String,
    new_password: String,
) -> Result<AccountState, String> {
    let email = email.trim().to_string();
    let code = code.trim().to_string();
    if email.is_empty() {
        return Err("email|请输入注册邮箱".into());
    }
    if code.is_empty() {
        return Err("code|请输入验证码".into());
    }
    if new_password.is_empty() {
        return Err("new_password|请输入新密码".into());
    }
    let stored = load_stored(&app);
    let client = http_client()?;
    let reply = post_json(
        &client,
        &format!("{}/api/auth/password-reset/verify", stored.server),
        json!({ "email": email, "code": code, "new_password": new_password }),
        None,
    )
    .await?;
    if !ok_reply(&reply) {
        return Err(failure_for(&reply, "new_password"));
    }
    clear_stored(&app);
    let cleared = StoredAccount {
        server: stored.server.clone(),
        ..Default::default()
    };
    Ok(state_from(&cleared, None))
}

#[tauri::command]
pub async fn account_logout(app: AppHandle) -> Result<AccountState, String> {
    let stored = load_stored(&app);
    if !stored.token.trim().is_empty() {
        if let Ok(client) = http_client() {
            let _ = post_json(
                &client,
                &format!("{}/api/auth/logout", stored.server),
                json!({}),
                Some(&stored.token),
            )
            .await;
        }
    }
    clear_stored(&app);
    let cleared = StoredAccount {
        server: stored.server.clone(),
        ..Default::default()
    };
    Ok(state_from(&cleared, None))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reply(status: u16, error: &str) -> ApiReply {
        ApiReply {
            status,
            body: json!({ "error": error }),
            retry_after: None,
        }
    }

    #[test]
    fn server_errors_are_translated() {
        assert_eq!(
            describe_failure(&reply(401, "invalid email or password")),
            "邮箱或密码错误"
        );
        assert_eq!(
            describe_failure(&reply(409, "email already exists")),
            "邮箱已被注册"
        );
        assert_eq!(
            describe_failure(&reply(400, "invalid input: password must be at least 8 characters")),
            "密码至少 8 位"
        );
        assert_eq!(
            describe_failure(&reply(400, "invalid input: username must be 3-32 characters of letters, digits or underscore")),
            "用户名需为 3–32 位字母、数字或下划线"
        );
        let mut rate = reply(429, "too many failed attempts");
        rate.retry_after = Some(30);
        assert_eq!(
            describe_failure(&rate),
            "登录失败次数过多，请稍后再试（30 秒后可重试）"
        );
    }

    #[test]
    fn auth_response_is_decoded_into_local_account() {
        let stored = StoredAccount {
            server: "http://example.test".into(),
            ..Default::default()
        };
        let body = json!({
            "user": {"id": 3, "username": "alice", "email": "alice@example.com", "created_at": "2026-12-24T10:00:00Z"},
            "token": "abc123",
            "expires_at": "2027-01-23T10:00:00Z"
        });
        let account = decode_auth(&stored, &body).unwrap();
        assert_eq!(account.token, "abc123");
        assert_eq!(account.user_id, 3);
        assert_eq!(account.username, "alice");
        assert_eq!(account.email, "alice@example.com");
        assert_eq!(account.expires_at, "2027-01-23T10:00:00Z");
        assert!(decode_auth(&stored, &json!({"user": {}})).is_err());
    }

    #[test]
    fn state_reports_logged_in_only_with_token() {
        let stored = StoredAccount {
            server: "http://example.test".into(),
            token: "tok".into(),
            username: "alice".into(),
            ..Default::default()
        };
        assert!(state_from(&stored, None).logged_in);
        let cleared = StoredAccount {
            server: stored.server.clone(),
            ..Default::default()
        };
        assert!(!state_from(&cleared, None).logged_in);
    }

    #[test]
    fn retry_after_seconds_in_body_is_used_without_header() {
        let mut rate = reply(429, "verification code requested too frequently");
        rate.body["retry_after_seconds"] = json!(42);
        rate.body["hourly_limit"] = json!(false);
        assert_eq!(
            describe_failure(&rate),
            "验证码发送过于频繁，请稍后再试（42 秒后可重试）"
        );
        let mut hourly = reply(429, "verification code requested too frequently");
        hourly.body["retry_after_seconds"] = json!(600);
        hourly.body["hourly_limit"] = json!(true);
        assert_eq!(
            describe_failure(&hourly),
            "该邮箱本小时验证码发送次数已达上限，请稍后再试（600 秒后可重试）"
        );
    }

    #[test]
    fn password_errors_are_translated() {
        assert_eq!(
            describe_failure(&reply(401, "old password is incorrect")),
            "当前密码不正确"
        );
        assert_eq!(
            describe_failure(&reply(401, "account not found")),
            "账号不存在"
        );
    }

    #[test]
    fn failures_carry_the_field_to_highlight() {
        assert_eq!(
            failure_for(&reply(401, "invalid email or password"), "password"),
            "password|邮箱或密码错误"
        );
        assert_eq!(
            failure_for(
                &reply(400, "invalid input: password must be at least 8 characters"),
                "new_password"
            ),
            "new_password|密码至少 8 位"
        );
        assert_eq!(
            failure_for(&reply(409, "username already exists"), "password"),
            "username|用户名已被占用"
        );
        assert_eq!(
            failure_for(&reply(400, "verification code is incorrect"), "password"),
            "code|验证码不正确"
        );
    }
}
