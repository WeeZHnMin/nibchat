use std::fs;
use std::path::PathBuf;
use std::sync::Mutex;
use tauri::{AppHandle, Manager};

const DEFAULT_PROVIDER: &str = "deepseek";
const DEFAULT_BASE_URL: &str = "https://api.deepseek.com/v1";
const DEFAULT_MODEL: &str = "deepseek-chat";

fn default_provider() -> String {
    DEFAULT_PROVIDER.into()
}

fn default_base_url() -> String {
    DEFAULT_BASE_URL.into()
}

fn default_model() -> String {
    DEFAULT_MODEL.into()
}

#[derive(Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelConfig {
    #[serde(default = "default_provider")]
    provider: String,
    #[serde(default = "default_base_url")]
    base_url: String,
    #[serde(default = "default_model")]
    model: String,
    #[serde(default)]
    api_key: String,

    #[serde(default)]
    reasoning_effort: String,

    #[serde(default, skip_serializing)]
    thinking: bool,

    #[serde(default = "default_protocol")]
    protocol: String,

    #[serde(default, skip_serializing_if = "Option::is_none")]
    doubao: Option<DoubaoConfig>,
}

fn default_protocol() -> String {
    "openai".into()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Protocol {
    OpenAi,
    Doubao,
}

impl Protocol {
    pub fn as_str(self) -> &'static str {
        match self {
            Protocol::OpenAi => "openai",
            Protocol::Doubao => "doubao",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "" | "openai" | "open_ai" => Some(Protocol::OpenAi),
            "doubao" => Some(Protocol::Doubao),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct DoubaoConfig {
    pub mode: String,

    pub model_key: String,

    pub allow_tools: bool,
}

impl Default for DoubaoConfig {
    fn default() -> Self {
        Self {
            mode: "fast".into(),
            model_key: "0".into(),
            allow_tools: true,
        }
    }
}

impl ModelConfig {
    // 只有「配置写着 doubao」且「确实有豆包配置段」才算豆包，否则回退 openai。
    pub fn effective_protocol(&self) -> Protocol {
        match Protocol::parse(&self.protocol) {
            Some(Protocol::Doubao) if self.doubao.is_some() => Protocol::Doubao,
            _ => Protocol::OpenAi,
        }
    }
}

pub const REASONING_LEVELS: [&str; 4] = ["off", "low", "medium", "high"];

fn normalize_effort(effort: &str, legacy_thinking: bool) -> String {
    let trimmed = effort.trim().to_ascii_lowercase();
    if REASONING_LEVELS.contains(&trimmed.as_str()) {
        return trimmed;
    }
    if legacy_thinking {
        "medium".into()
    } else {
        "off".into()
    }
}

impl Default for ModelConfig {
    fn default() -> Self {
        Self {
            provider: default_provider(),
            base_url: default_base_url(),
            model: default_model(),
            api_key: String::new(),
            reasoning_effort: "off".into(),
            thinking: false,
            protocol: default_protocol(),
            doubao: None,
        }
    }
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelConfigView {
    provider: String,
    base_url: String,
    model: String,
    reasoning_effort: String,
    has_api_key: bool,
    api_key_hint: String,

    protocol: String,
    doubao: Option<DoubaoConfig>,
}

fn mask_key(key: &str) -> String {
    let chars: Vec<char> = key.chars().collect();
    if chars.is_empty() {
        String::new()
    } else if chars.len() <= 4 {
        "••••".into()
    } else {
        let tail: String = chars[chars.len() - 4..].iter().collect();
        format!("••••{tail}")
    }
}

impl From<&ModelConfig> for ModelConfigView {
    fn from(config: &ModelConfig) -> Self {
        Self {
            provider: config.provider.clone(),
            base_url: config.base_url.clone(),
            model: config.model.clone(),
            reasoning_effort: config.reasoning_effort.clone(),
            has_api_key: !config.api_key.is_empty(),
            api_key_hint: mask_key(&config.api_key),
            protocol: config.effective_protocol().as_str().to_string(),
            doubao: config.doubao.clone(),
        }
    }
}

pub struct ModelSettings(Mutex<ModelConfig>);

fn config_path(app: &AppHandle) -> Result<PathBuf, String> {
    crate::app::paths::config_dir(app).map(|path| path.join("models.json"))
}

fn validate(config: &ModelConfig) -> Result<(), String> {
    if config.effective_protocol() == Protocol::Doubao {
        return Ok(());
    }
    if !["deepseek", "custom"].contains(&config.provider.as_str()) {
        return Err("未知的模型服务商".into());
    }
    if !(config.base_url.starts_with("https://") || config.base_url.starts_with("http://")) {
        return Err("接口地址必须以 http:// 或 https:// 开头".into());
    }
    if config.model.trim().is_empty() {
        return Err("请填写模型名称".into());
    }
    Ok(())
}

fn save_file(app: &AppHandle, config: &ModelConfig) -> Result<(), String> {
    let path = config_path(app)?;
    if let Some(directory) = path.parent() {
        fs::create_dir_all(directory).map_err(|error| error.to_string())?;
    }
    let bytes = serde_json::to_vec_pretty(config).map_err(|error| error.to_string())?;
    fs::write(path, bytes).map_err(|error| error.to_string())
}

impl ModelSettings {
    pub fn load(app: &AppHandle) -> Self {
        let config = config_path(app)
            .ok()
            .and_then(|path| fs::read(path).ok())
            .and_then(|bytes| serde_json::from_slice::<ModelConfig>(&bytes).ok())
            .map(|mut config| {
                config.reasoning_effort = normalize_effort(&config.reasoning_effort, config.thinking);

                if config.effective_protocol() == Protocol::OpenAi
                    && config.protocol != Protocol::OpenAi.as_str()
                {
                    config.protocol = Protocol::OpenAi.as_str().to_string();
                }
                config
            })
            .filter(|config| validate(config).is_ok())
            .unwrap_or_default();
        Self(Mutex::new(config))
    }
}

pub fn protocol(app: &AppHandle) -> Protocol {
    app.state::<ModelSettings>()
        .0
        .lock()
        .map(|config| config.effective_protocol())
        .unwrap_or(Protocol::OpenAi)
}

pub fn doubao_config(app: &AppHandle) -> DoubaoConfig {
    app.state::<ModelSettings>()
        .0
        .lock()
        .ok()
        .and_then(|config| config.doubao.clone())
        .unwrap_or_default()
}

pub struct RequestConfig {
    pub base_url: String,
    pub model: String,
    pub api_key: String,
    pub reasoning_effort: String,
}

pub fn snapshot(app: &AppHandle) -> Result<RequestConfig, String> {
    let state = app.state::<ModelSettings>();
    let config = state.0.lock().map_err(|error| error.to_string())?;
    Ok(RequestConfig {
        base_url: config.base_url.clone(),
        model: config.model.clone(),
        api_key: config.api_key.clone(),
        reasoning_effort: config.reasoning_effort.clone(),
    })
}

#[tauri::command]
pub fn model_config_path(app: AppHandle) -> Result<String, String> {
    config_path(&app).map(|path| path.display().to_string())
}

#[tauri::command]
pub fn get_model_config(state: tauri::State<ModelSettings>) -> Result<ModelConfigView, String> {
    state
        .0
        .lock()
        .map(|config| ModelConfigView::from(&*config))
        .map_err(|error| error.to_string())
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SaveModelInput {
    #[serde(default)]
    pub provider: String,
    pub base_url: String,
    pub model: String,
    pub reasoning_effort: String,
    #[serde(default)]
    pub api_key: Option<String>,

    #[serde(default)]
    pub protocol: Option<String>,

    #[serde(default)]
    pub doubao: Option<DoubaoConfig>,
}

fn normalize_doubao(input: DoubaoConfig) -> DoubaoConfig {
    let expert = matches!(
        input.mode.trim().to_ascii_lowercase().as_str(),
        "expert" | "e" | "专家" | "3" | "deep" | "think"
    );
    DoubaoConfig {
        mode: if expert { "expert" } else { "fast" }.to_string(),
        model_key: if expert { "3" } else { "0" }.to_string(),
        allow_tools: input.allow_tools,
    }
}

#[tauri::command]
pub fn save_model_config(
    app: AppHandle,
    input: SaveModelInput,
    state: tauri::State<ModelSettings>,
) -> Result<ModelConfigView, String> {
    let mut current = state.0.lock().map_err(|error| error.to_string())?;
    let mut next = current.clone();
    next.provider = input.provider.trim().to_lowercase();
    next.base_url = input.base_url.trim().trim_end_matches('/').to_string();
    next.model = input.model.trim().to_string();
    next.reasoning_effort = normalize_effort(&input.reasoning_effort, false);
    next.thinking = false;
    if let Some(key) = input.api_key {
        let key = key.trim();
        if !key.is_empty() {
            next.api_key = key.to_string();
        }
    }
    if let Some(protocol) = input.protocol.as_deref() {
        next.protocol = Protocol::parse(protocol)
            .ok_or_else(|| "未知的协议".to_string())?
            .as_str()
            .to_string();
    }
    if let Some(doubao) = input.doubao.clone() {
        next.doubao = Some(normalize_doubao(doubao));
    }

    if next.protocol == Protocol::Doubao.as_str() && next.doubao.is_none() {
        next.doubao = Some(DoubaoConfig::default());
    }
    validate(&next)?;
    save_file(&app, &next)?;
    *current = next.clone();
    Ok(ModelConfigView::from(&next))
}

#[tauri::command]
pub fn set_reasoning_effort(
    app: AppHandle,
    effort: String,
    state: tauri::State<ModelSettings>,
) -> Result<ModelConfigView, String> {
    let mut current = state.0.lock().map_err(|error| error.to_string())?;
    let mut next = current.clone();
    next.reasoning_effort = normalize_effort(&effort, false);
    save_file(&app, &next)?;
    *current = next.clone();
    Ok(ModelConfigView::from(&next))
}

const TEST_TIMEOUT_SECS: u64 = 20;

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelTestResult {
    pub elapsed_ms: u64,
    pub model: String,
    pub reply: String,
}

fn is_local_endpoint(base_url: &str) -> bool {
    let base = base_url.to_ascii_lowercase();
    base.contains("localhost") || base.contains("127.0.0.1") || base.contains("0.0.0.0")
}

fn shorten(text: &str, limit: usize) -> String {
    let trimmed = text.trim();
    let mut kept: String = trimmed.chars().take(limit).collect();
    if trimmed.chars().count() > limit {
        kept.push('…');
    }
    kept
}

#[tauri::command]
pub fn set_active_model(
    app: AppHandle,
    model: String,
    state: tauri::State<ModelSettings>,
) -> Result<ModelConfigView, String> {
    let trimmed = model.trim();
    if trimmed.is_empty() {
        return Err("模型名不能为空".into());
    }
    let mut current = state.0.lock().map_err(|error| error.to_string())?;
    let mut next = current.clone();
    next.model = trimmed.to_string();
    save_file(&app, &next)?;
    *current = next.clone();
    Ok(ModelConfigView::from(&next))
}

#[tauri::command]
pub async fn list_saved_models(state: tauri::State<'_, ModelSettings>) -> Result<Vec<String>, String> {
    let (base_url, api_key) = {
        let config = state.0.lock().map_err(|error| error.to_string())?;
        (config.base_url.clone(), config.api_key.clone())
    };
    fetch_models(&base_url, &api_key).await
}

#[tauri::command]
pub async fn list_models(
    provider: String,
    base_url: String,
    api_key: Option<String>,
    state: tauri::State<'_, ModelSettings>,
) -> Result<Vec<String>, String> {
    let _ = provider;
    let saved_key = state
        .0
        .lock()
        .map(|config| config.api_key.clone())
        .map_err(|error| error.to_string())?;
    let key = pick_api_key(api_key, saved_key);
    let base = base_url.trim().trim_end_matches('/');
    if !(base.starts_with("https://") || base.starts_with("http://")) {
        return Err("接口地址必须以 http:// 或 https:// 开头".into());
    }
    if key.is_empty() && !is_local_endpoint(base) {
        return Err("尚未设置 API Key，请先填写再获取模型列表".into());
    }
    fetch_models(base, &key).await
}

async fn fetch_models(base: &str, key: &str) -> Result<Vec<String>, String> {
    let base = base.trim().trim_end_matches('/');
    if !(base.starts_with("https://") || base.starts_with("http://")) {
        return Err("接口地址必须以 http:// 或 https:// 开头".into());
    }
    if key.is_empty() && !is_local_endpoint(base) {
        return Err("尚未设置 API Key，请先填写再获取模型列表".into());
    }

    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(TEST_TIMEOUT_SECS))
        .build()
        .map_err(|error| format!("无法创建请求：{error}"))?;
    let url = format!("{base}/models");
    let mut request = client.get(&url);
    if !key.is_empty() {
        request = request.bearer_auth(key);
    }
    let response = request.send().await.map_err(|error| {
        if error.is_timeout() {
            format!("连接超时（{TEST_TIMEOUT_SECS} 秒），请检查接口地址与网络")
        } else {
            format!("无法连接 {url}：{error}")
        }
    })?;
    let status = response.status();
    let text = response.text().await.unwrap_or_default();
    if !status.is_success() {
        return Err(format!(
            "获取模型列表失败（{}）：{}",
            status.as_u16(),
            crate::agent::providers::extract_error_message(&text)
        ));
    }
    let value: serde_json::Value = serde_json::from_str(&text).map_err(|_| {
        "服务返回的内容不是 JSON，请确认接口地址指向 OpenAI 兼容服务".to_string()
    })?;
    let mut names: Vec<String> = value
        .get("data")
        .and_then(|data| data.as_array())
        .map(|items| {
            items
                .iter()
                .filter_map(|item| item.get("id").and_then(|id| id.as_str()))
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();
    names.sort();
    names.dedup();
    if names.is_empty() {
        return Err("服务没有返回任何模型".into());
    }
    Ok(names)
}

fn pick_api_key(typed: Option<String>, saved: String) -> String {
    typed
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .unwrap_or(saved)
}

#[tauri::command]
pub async fn test_model_config(
    provider: String,
    base_url: String,
    model: String,
    api_key: Option<String>,
    state: tauri::State<'_, ModelSettings>,
) -> Result<ModelTestResult, String> {
    let saved_key = state
        .0
        .lock()
        .map(|config| config.api_key.clone())
        .map_err(|error| error.to_string())?;
    let key = pick_api_key(api_key, saved_key);

    let candidate = ModelConfig {
        provider: provider.trim().to_lowercase(),
        base_url: base_url.trim().trim_end_matches('/').to_string(),
        model: model.trim().to_string(),
        api_key: key.clone(),
        reasoning_effort: "off".into(),
        thinking: false,
        ..ModelConfig::default()
    };
    validate(&candidate)?;
    if key.is_empty() && !is_local_endpoint(&candidate.base_url) {
        return Err("尚未设置 API Key，请先填写再测试".into());
    }

    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(TEST_TIMEOUT_SECS))
        .build()
        .map_err(|error| format!("无法创建请求：{error}"))?;
    let body = serde_json::json!({
        "model": candidate.model,
        "messages": [{ "role": "user", "content": "你好" }],
        "stream": false,
        "max_tokens": 16,
    });
    let url = format!("{}/chat/completions", candidate.base_url);
    let mut request = client.post(&url).json(&body);
    if !key.is_empty() {
        request = request.bearer_auth(&key);
    }

    let started = std::time::Instant::now();
    let response = request.send().await.map_err(|error| {
        if error.is_timeout() {
            format!("连接超时（{TEST_TIMEOUT_SECS} 秒），请检查接口地址与网络")
        } else {
            format!("无法连接 {url}：{error}")
        }
    })?;
    let status = response.status();
    let text = response.text().await.unwrap_or_default();
    let elapsed_ms = started.elapsed().as_millis() as u64;

    if !status.is_success() {
        return Err(format!(
            "请求失败（{}）：{}",
            status.as_u16(),
            crate::agent::providers::extract_error_message(&text)
        ));
    }
    let value: serde_json::Value = serde_json::from_str(&text).map_err(|_| {
        "服务返回的内容不是 JSON，请确认接口地址指向 OpenAI 兼容服务".to_string()
    })?;
    let reply = value
        .get("choices")
        .and_then(|choices| choices.get(0))
        .and_then(|choice| choice.get("message"))
        .and_then(|message| message.get("content"))
        .and_then(|content| content.as_str())
        .unwrap_or("");
    let used_model = value
        .get("model")
        .and_then(|value| value.as_str())
        .filter(|value| !value.is_empty())
        .unwrap_or(&candidate.model)
        .to_string();

    Ok(ModelTestResult {
        elapsed_ms,
        model: used_model,
        reply: if reply.trim().is_empty() {
            "服务已响应".into()
        } else {
            shorten(reply, 60)
        },
    })
}

#[tauri::command]
pub fn clear_model_api_key(
    app: AppHandle,
    state: tauri::State<ModelSettings>,
) -> Result<ModelConfigView, String> {
    let mut current = state.0.lock().map_err(|error| error.to_string())?;
    let mut next = current.clone();
    next.api_key.clear();
    save_file(&app, &next)?;
    *current = next.clone();
    Ok(ModelConfigView::from(&next))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typed_key_wins_and_blank_falls_back_to_saved() {
        assert_eq!(pick_api_key(Some("  sk-new ".into()), "sk-old".into()), "sk-new");
        assert_eq!(pick_api_key(Some("   ".into()), "sk-old".into()), "sk-old");
        assert_eq!(pick_api_key(None, "sk-old".into()), "sk-old");
        assert_eq!(pick_api_key(None, String::new()), "");
    }

    #[test]
    fn local_endpoints_do_not_need_a_key() {
        assert!(is_local_endpoint("http://localhost:11434/v1"));
        assert!(is_local_endpoint("http://127.0.0.1:1234/v1"));
        assert!(!is_local_endpoint("https://api.deepseek.com/v1"));
    }

    #[test]
    fn test_result_serializes_camel_case() {
        let value = serde_json::to_value(ModelTestResult {
            elapsed_ms: 812,
            model: "deepseek-chat".into(),
            reply: "嗨".into(),
        })
        .unwrap();
        assert_eq!(value["elapsedMs"], 812);
        assert_eq!(value["model"], "deepseek-chat");
        assert_eq!(value["reply"], "嗨");
        assert!(value.get("elapsed_ms").is_none());
    }

    #[test]
    fn short_replies_are_not_truncated() {
        assert_eq!(shorten("  嗨  ", 60), "嗨");
        assert_eq!(shorten("一二三四", 3), "一二三…");
    }

    #[test]
    fn legacy_thinking_flag_migrates_to_effort() {
        assert_eq!(normalize_effort("", true), "medium");
        assert_eq!(normalize_effort("", false), "off");
        assert_eq!(normalize_effort("  HIGH ", false), "high");
        assert_eq!(normalize_effort("bogus", false), "off");
    }

    #[test]
    fn reasoning_effort_accepts_only_known_levels() {
        for level in REASONING_LEVELS {
            assert_eq!(normalize_effort(level, false), level);
        }
        assert_eq!(normalize_effort("max", false), "off");
    }

    #[test]
    fn legacy_config_file_still_loads() {
        let raw = r#"{
            "provider": "deepseek",
            "baseUrl": "https://api.deepseek.com/v1",
            "model": "deepseek-chat",
            "apiKey": "sk-x",
            "thinking": true
        }"#;
        let mut config: ModelConfig = serde_json::from_str(raw).unwrap();
        assert_eq!(config.reasoning_effort, "");
        config.reasoning_effort = normalize_effort(&config.reasoning_effort, config.thinking);
        assert_eq!(config.reasoning_effort, "medium");
    }

    #[test]
    fn legacy_thinking_flag_is_not_written_back() {
        let config = ModelConfig {
            reasoning_effort: "high".into(),
            thinking: true,
            ..ModelConfig::default()
        };
        let value = serde_json::to_value(&config).unwrap();
        assert_eq!(value["reasoningEffort"], "high");
        assert!(value.get("thinking").is_none());
    }

    #[test]
    fn empty_effort_means_off_for_the_request() {
        let config = ModelConfig {
            reasoning_effort: normalize_effort("", false),
            ..ModelConfig::default()
        };
        assert_eq!(config.reasoning_effort, "off");
    }

    #[test]
    fn invalid_candidates_are_rejected_before_requesting() {
        let bad_scheme = ModelConfig {
            provider: "deepseek".into(),
            base_url: "api.deepseek.com".into(),
            model: "deepseek-chat".into(),
            api_key: "sk".into(),
            reasoning_effort: "off".into(),
            thinking: false,
            ..ModelConfig::default()
        };
        assert!(validate(&bad_scheme).is_err());

        let no_model = ModelConfig {
            base_url: "https://api.deepseek.com/v1".into(),
            model: "  ".into(),
            ..bad_scheme
        };
        assert!(validate(&no_model).is_err());
    }

    #[test]
    fn legacy_config_without_protocol_is_openai() {
        let raw = r#"{
            "provider": "custom",
            "baseUrl": "http://127.0.0.1:8788/v1",
            "model": "m",
            "apiKey": "k",
            "reasoningEffort": "medium"
        }"#;
        let config: ModelConfig = serde_json::from_str(raw).unwrap();
        assert_eq!(config.protocol, "openai");
        assert_eq!(config.effective_protocol(), Protocol::OpenAi);
        assert!(validate(&config).is_ok());
    }

    #[test]
    fn stray_doubao_protocol_without_block_falls_back_to_openai() {
        let raw = r#"{
            "protocol": "doubao",
            "provider": "custom",
            "baseUrl": "http://127.0.0.1:8788/v1",
            "model": "m",
            "apiKey": "k",
            "reasoningEffort": "high"
        }"#;
        let config: ModelConfig = serde_json::from_str(raw).unwrap();
        assert_eq!(config.effective_protocol(), Protocol::OpenAi);

        let view = ModelConfigView::from(&config);
        assert_eq!(view.protocol, "openai");
        assert!(view.doubao.is_none());
    }

    #[test]
    fn doubao_protocol_with_block_is_effective() {
        let config = ModelConfig {
            protocol: "doubao".into(),
            doubao: Some(DoubaoConfig::default()),
            ..ModelConfig::default()
        };
        assert_eq!(config.effective_protocol(), Protocol::Doubao);

        assert!(validate(&config).is_ok());
    }

    #[test]
    fn unknown_protocol_value_degrades_to_openai() {
        let config = ModelConfig {
            protocol: "gemini".into(),
            ..ModelConfig::default()
        };
        assert_eq!(config.effective_protocol(), Protocol::OpenAi);
    }

    #[test]
    fn doubao_mode_normalization() {
        let expert = normalize_doubao(DoubaoConfig {
            mode: "专家".into(),
            model_key: "".into(),
            allow_tools: true,
        });
        assert_eq!(expert.mode, "expert");
        assert_eq!(expert.model_key, "3");

        let fast = normalize_doubao(DoubaoConfig {
            mode: "whatever".into(),
            model_key: "9".into(),
            allow_tools: false,
        });
        assert_eq!(fast.mode, "fast");
        assert_eq!(fast.model_key, "0");
        assert!(!fast.allow_tools);
    }

    #[test]
    fn view_serializes_doubao_block() {
        let config = ModelConfig {
            protocol: "doubao".into(),
            doubao: Some(DoubaoConfig {
                mode: "expert".into(),
                model_key: "3".into(),
                allow_tools: true,
            }),
            ..ModelConfig::default()
        };
        let value = serde_json::to_value(ModelConfigView::from(&config)).unwrap();
        assert_eq!(value["protocol"], "doubao");
        assert_eq!(value["doubao"]["mode"], "expert");
        assert_eq!(value["doubao"]["modelKey"], "3");
        assert_eq!(value["doubao"]["allowTools"], true);
    }
}
