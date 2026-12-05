//! 翻译用的模型选择。和聊天室的模型是**分开**的两份配置：
//! 聊天切到 deepseek 不影响翻译，翻译选了豆包也不影响聊天。

use std::fs;
use std::path::PathBuf;
use tauri::AppHandle;

use crate::agent::models::{self, Protocol};

#[derive(Clone, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TranslateConfig {
    /// "doubao" 或 "openai"，空串表示跟随聊天室当前协议。
    #[serde(default)]
    pub protocol: String,
    /// 只在 openai 协议下有意义；空串表示用主配置里的模型名。
    #[serde(default)]
    pub model: String,
    /// 只在豆包协议下有意义：fast / expert。
    #[serde(default = "default_doubao_mode")]
    pub doubao_mode: String,
    /// off / low / medium / high。空串表示跟随主配置。
    #[serde(default)]
    pub reasoning_effort: String,
}

fn default_doubao_mode() -> String {
    "fast".into()
}

impl Default for TranslateConfig {
    fn default() -> Self {
        Self {
            protocol: String::new(),
            model: String::new(),
            doubao_mode: default_doubao_mode(),
            reasoning_effort: String::new(),
        }
    }
}

impl TranslateConfig {
    /// 空串表示「跟聊天室走」，所以要先落到实际协议上。
    ///
    /// 豆包那条翻译链路暂时停用（要走上传 + attachment_block，太长），
    /// 所以就算配置里写着 doubao 也按 OpenAI 处理，免得界面上显示豆包
    /// 却根本翻不出东西。
    pub fn effective_protocol(&self, app: &AppHandle) -> Protocol {
        match self.protocol.as_str() {
            "openai" => Protocol::OpenAi,
            "doubao" => Protocol::OpenAi,
            _ => match models::protocol(app) {
                // 跟随聊天室时同理：聊天室用豆包也不借给翻译。
                Protocol::Doubao => Protocol::OpenAi,
                other => other,
            },
        }
    }

    /// OpenAI 协议下要用的模型名。没单独指定就用主配置的。
    pub fn effective_model(&self, app: &AppHandle) -> String {
        if !self.model.trim().is_empty() {
            return self.model.trim().to_string();
        }
        models::snapshot(app)
            .map(|config| config.model)
            .unwrap_or_default()
    }

    /// 思考强度。空串跟随主配置。
    pub fn effective_reasoning(&self, app: &AppHandle) -> String {
        if !self.reasoning_effort.trim().is_empty() {
            return self.reasoning_effort.trim().to_string();
        }
        models::snapshot(app)
            .map(|config| config.reasoning_effort)
            .unwrap_or_default()
    }

    /// 卡片上显示的文字。豆包的 label 已经自带「豆包 · X」，
    /// OpenAI 的要补上协议前缀，免得只看到一个模型名不知道走的哪家。
    pub fn display(&self, app: &AppHandle) -> String {
        let base = match self.effective_protocol(app) {
            Protocol::Doubao => self.label(app),
            Protocol::OpenAi => format!("OpenAI · {}", self.label(app)),
        };
        let effort = self.effective_reasoning(app);
        match effort.as_str() {
            "" | "off" => base,
            "low" => format!("{base} · 低"),
            "medium" => format!("{base} · 中"),
            "high" => format!("{base} · 高"),
            _ => base,
        }
    }

    pub fn label(&self, app: &AppHandle) -> String {
        match self.effective_protocol(app) {
            Protocol::Doubao => {
                let mode = if self.doubao_mode == "expert" {
                    "专家"
                } else {
                    "快速"
                };
                format!("豆包 · {mode}")
            }
            Protocol::OpenAi => {
                let model = self.effective_model(app);
                if model.is_empty() {
                    "OpenAI 协议".to_string()
                } else {
                    model
                }
            }
        }
    }
}

fn config_path(app: &AppHandle) -> Result<PathBuf, String> {
    crate::app::paths::config_dir(app).map(|path| path.join("translate.json"))
}

pub fn load(app: &AppHandle) -> TranslateConfig {
    let Ok(path) = config_path(app) else {
        return TranslateConfig::default();
    };
    let Ok(bytes) = fs::read(path) else {
        return TranslateConfig::default();
    };
    serde_json::from_slice(&bytes).unwrap_or_default()
}

pub fn save(app: &AppHandle, config: &TranslateConfig) -> Result<(), String> {
    let path = config_path(app)?;
    let bytes = serde_json::to_vec_pretty(config).map_err(|error| error.to_string())?;
    fs::write(path, bytes).map_err(|error| error.to_string())
}

#[tauri::command]
pub fn get_translate_config(app: AppHandle) -> TranslateConfig {
    load(&app)
}

#[tauri::command]
pub fn set_translate_config(app: AppHandle, config: TranslateConfig) -> Result<(), String> {
    save(&app, &config)
}
