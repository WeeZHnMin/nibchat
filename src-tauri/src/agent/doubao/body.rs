//! 请求体构造（纯函数，便于快照测试）。
//!
//! 网页端的协议是「一次只发一条新消息」：上下文由服务端按 `conversation_id`
//! 保存，客户端只负责回传三个游标（会话 id / 分段 id / 消息序号）。
//! 所以这里没有「拼历史」的逻辑，也不该有。

use serde_json::json;

/// 对话形态的两档：快速 / 专家。专家的差别就是三个字段取值。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Mode {
    #[default]
    Fast,
    Expert,
}

impl Mode {
    /// `option.need_deep_think`
    pub fn need_deep_think(self) -> i32 {
        match self {
            Mode::Fast => 0,
            Mode::Expert => 3,
        }
    }

    /// `model_item_key`（`model_config` / `aggregate_params` / `conversation_init_ext` 三处共用）
    pub fn model_item_key(self) -> &'static str {
        match self {
            Mode::Fast => "0",
            Mode::Expert => "3",
        }
    }

    /// `ext.use_deep_think`
    pub fn use_deep_think(self) -> &'static str {
        match self {
            Mode::Fast => "0",
            Mode::Expert => "3",
        }
    }

    /// 界面上要显示档位名，P2 接入时用。
    #[allow(dead_code)]
    pub fn label(self) -> &'static str {
        match self {
            Mode::Fast => "快速",
            Mode::Expert => "专家",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "fast" | "f" | "快速" | "0" | "quick" => Some(Mode::Fast),
            "expert" | "e" | "专家" | "3" | "deep" | "think" => Some(Mode::Expert),
            _ => None,
        }
    }
}

/// 每条消息要三个新 uuid。测试里可以注入固定值。
pub struct TurnIds {
    pub local_message_id: String,
    pub block_id: String,
    pub unique_key: String,
}

impl TurnIds {
    pub fn fresh() -> Self {
        Self {
            local_message_id: crate::agent::doubao::util::uuid4(),
            block_id: crate::agent::doubao::util::uuid4(),
            unique_key: crate::agent::doubao::util::uuid4(),
        }
    }
}

/// 一轮请求需要的全部输入。
pub struct Turn<'a> {
    pub bot_id: &'a str,
    pub text: &'a str,
    /// 空字符串 = 首轮（会要求服务端新建会话）
    pub conversation_id: &'a str,
    pub section_id: &'a str,
    pub last_message_index: Option<i64>,
    pub mode: Mode,
    pub now_ms: u64,
    pub now_sec: u64,
}

const LOCAL_PERMISSIONS: [&str; 3] = [
    "ACCESS_COARSE_LOCATION",
    "ACCESS_FINE_LOCATION",
    "ACCESS_BACKGROUND_LOCATION",
];

fn local_permissions() -> serde_json::Value {
    serde_json::Value::Array(
        LOCAL_PERMISSIONS
            .iter()
            .map(|name| json!({"permission_name": name, "status": 3}))
            .collect(),
    )
}

pub fn build_body(turn: &Turn, ids: &TurnIds) -> String {
    let first_turn = turn.conversation_id.is_empty();
    let key = turn.mode.model_item_key();

    let client_meta = if first_turn {
        json!({
            "bot_id": turn.bot_id,
            "local_permissions": local_permissions(),
            "local_conversation_id": format!("local_{}", turn.now_ms),
            "conversation_id": "",
            "last_section_id": "",
            "last_message_index": null,
        })
    } else {
        json!({
            "bot_id": turn.bot_id,
            "local_permissions": local_permissions(),
            "conversation_id": turn.conversation_id,
            "last_section_id": turn.section_id,
            "last_message_index": turn.last_message_index,
        })
    };

    let messages = json!([{
        "local_message_id": ids.local_message_id,
        "content_block": [{
            "block_type": 10000,
            "content": {
                "text_block": {
                    "text": turn.text,
                    "icon_url": "",
                    "icon_url_dark": "",
                    "summary": "",
                },
                "pc_event_block": "",
            },
            "block_id": ids.block_id,
            "parent_id": "",
            "meta_info": [],
            "extra_info": {},
            "append_fields": [],
        }],
        "message_status": 0,
    }]);

    // 首轮与非首轮共同的字段
    let mut option = json!({
        "send_message_scene": "",
        "create_time_ms": turn.now_ms,
        "collect_id": "",
        "is_audio": false,
        "answer_with_suggest": false,
        "agent_mode": 2,
        "tts_switch": false,
        "need_deep_think": turn.mode.need_deep_think(),
        "click_clear_context": false,
        "from_suggest": false,
        "is_regen": false,
        "is_replace": false,
        "is_from_click_option": false,
        "is_from_click_softlink": false,
        "disable_sse_cache": false,
        "select_text_action": "",
        "is_select_text": false,
        "resend_for_regen": false,
        "scene_type": 0,
        "unique_key": ids.unique_key,
        "start_seq": 0,
        "need_create_conversation": first_turn,
        "regen_query_id": [],
        "edit_query_id": [],
        "regen_instruction": "",
        "no_replace_for_regen": false,
        "message_from": 0,
        "shared_app_name": "",
        "shared_app_id": "",
        "sse_recv_event_options": {"support_chunk_delta": true},
        "support_lazy_fetch_stream": true,
        "is_ai_playground": false,
        "is_old_user": true,
        "queue_client_state": {
            "queue_enabled": true,
            "queue_is_empty": true,
            "queue_submit_mode": 2,
        },
        "recovery_option": {
            "is_recovery": false,
            "req_create_time_sec": turn.now_sec,
            "append_sse_event_scene": 0,
        },
        "message_storage_type": 0,
        "related_deleted_message_ids": {},
        "connector_info_list": [],
        "model_config": {
            "model_item_key": key,
            "model_extra_params": {},
            "reasoning_effort": 3,
        },
        "aggregate_params": {
            "mention_skill_list": "[]",
            "mention_plugin_list": "[]",
            "mention_ext": "[{}]",
            "conversation_mode": if first_turn { "1" } else { "" },
            "mode_id": "1",
            "model_item_key": key,
            "agent_mode": "2",
            "reasoning_effort": "3",
            "provider_id": "",
        },
        "conversation_mode": 1,
    });

    if first_turn {
        option["conversation_init_option"] = json!({"need_ack_conversation": true});
        option["conversation_init_ext"] =
            json!({"model_item_key": key, "reasoning_effort": "3", "mode_id": "1"});
        option["general_task_param"] = json!({"server_do_compare": true});
    } else {
        option["general_task_param"] = json!({
            "runtime_type": 0,
            "agent_task_param": {},
            "project_id": "",
            "server_do_compare": true,
        });
    }

    let mut ext = json!({
        "agent_mode": "2",
        "use_deep_think": turn.mode.use_deep_think(),
        "general_task_param": if first_turn {
            serde_json::to_string(&json!({"server_do_compare": true})).unwrap_or_default()
        } else {
            serde_json::to_string(&json!({
                "runtime_type": 0,
                "agent_task_param": {},
                "project_id": "",
                "server_do_compare": true,
            }))
            .unwrap_or_default()
        },
        "collection_id": "",
        "is_finish": "1",
        "commerce_credit_config_enable": "0",
    });
    if first_turn {
        ext["sub_conv_firstmet_type"] = json!("1");
        ext["conversation_init_option"] = json!("{\"need_ack_conversation\":true}");
    }

    json!({
        "client_meta": client_meta,
        "messages": messages,
        "option": option,
        "user_context": [],
        "ext": ext,
    })
    .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ids() -> TurnIds {
        TurnIds {
            local_message_id: "msg-1".into(),
            block_id: "blk-1".into(),
            unique_key: "uniq-1".into(),
        }
    }

    fn first_turn() -> Turn<'static> {
        Turn {
            bot_id: "bot",
            text: "你好",
            conversation_id: "",
            section_id: "",
            last_message_index: None,
            mode: Mode::Fast,
            now_ms: 1_700_000_000_000,
            now_sec: 1_700_000_000,
        }
    }

    #[test]
    fn text_lands_in_the_only_message() {
        let body = build_body(&first_turn(), &ids());
        let value: serde_json::Value = serde_json::from_str(&body).unwrap();
        let messages = value["messages"].as_array().unwrap();
        assert_eq!(messages.len(), 1, "协议只发一条新消息");
        assert_eq!(messages[0]["content_block"][0]["block_type"], 10000);
        assert_eq!(
            messages[0]["content_block"][0]["content"]["text_block"]["text"],
            "你好"
        );
    }

    #[test]
    fn first_turn_asks_server_to_create_conversation() {
        let value: serde_json::Value =
            serde_json::from_str(&build_body(&first_turn(), &ids())).unwrap();
        assert_eq!(value["option"]["need_create_conversation"], true);
        assert_eq!(value["client_meta"]["conversation_id"], "");
        assert!(value["client_meta"]["local_conversation_id"]
            .as_str()
            .unwrap()
            .starts_with("local_1700000000000"));
        assert_eq!(
            value["option"]["conversation_init_option"]["need_ack_conversation"],
            true
        );
        assert_eq!(value["ext"]["sub_conv_firstmet_type"], "1");
    }

    #[test]
    fn second_turn_carries_cursor_only() {
        let turn = Turn {
            conversation_id: "conv-9",
            section_id: "sec-9",
            last_message_index: Some(7),
            ..first_turn()
        };
        let value: serde_json::Value = serde_json::from_str(&build_body(&turn, &ids())).unwrap();
        assert_eq!(value["option"]["need_create_conversation"], false);
        assert_eq!(value["client_meta"]["conversation_id"], "conv-9");
        assert_eq!(value["client_meta"]["last_section_id"], "sec-9");
        assert_eq!(value["client_meta"]["last_message_index"], 7);
        // 次轮不再带初始化字段
        assert!(value["option"].get("conversation_init_option").is_none());
        assert!(value["option"].get("conversation_init_ext").is_none());
        assert!(value["ext"].get("sub_conv_firstmet_type").is_none());
    }

    #[test]
    fn expert_mode_flips_three_fields() {
        let turn = Turn {
            mode: Mode::Expert,
            ..first_turn()
        };
        let value: serde_json::Value = serde_json::from_str(&build_body(&turn, &ids())).unwrap();
        assert_eq!(value["option"]["need_deep_think"], 3);
        assert_eq!(value["option"]["model_config"]["model_item_key"], "3");
        assert_eq!(value["option"]["aggregate_params"]["model_item_key"], "3");
        assert_eq!(
            value["option"]["conversation_init_ext"]["model_item_key"],
            "3"
        );
        assert_eq!(value["ext"]["use_deep_think"], "3");
    }

    #[test]
    fn mode_parsing() {
        assert_eq!(Mode::parse("快速"), Some(Mode::Fast));
        assert_eq!(Mode::parse("专家"), Some(Mode::Expert));
        assert_eq!(Mode::parse("deep"), Some(Mode::Expert));
        assert_eq!(Mode::parse("nope"), None);
        assert_eq!(Mode::default(), Mode::Fast);
    }
}
