use serde_json::{json, Value};

use super::super::body::TurnIds;

const TASK_INPUT_JSON: &str = r#"{"agents_md":{"files":[],"state":2},"schema_version":1,"localConnectors":[],"project_context":{}}"#;

fn agent_task_param() -> Value {
    json!({
        "runtime_type": 1,
        "folder_name": "",
        "device_name": "",
        "workspace": "",
        "local_app_id": "",
        "local_device_id": ""
    })
}

pub fn build_body(
    bot_id: &str,
    text: &str,
    conversation_id: &str,
    section_id: &str,
    last_message_index: Option<i64>,
    now_ms: u64,
    now_sec: u64,
    ids: &TurnIds,
    model_key: &str,
    reasoning_effort: i64,
    model_extra_params: &Value,
) -> String {
    let first_turn = conversation_id.is_empty();
    let client_meta = if first_turn {
        json!({
            "local_conversation_id": format!("local_{now_ms}"),
            "conversation_id": "",
            "bot_id": bot_id,
            "last_section_id": "",
            "last_message_index": null,
            "local_permissions": [
                {"permission_name": "ACCESS_COARSE_LOCATION", "status": 3},
                {"permission_name": "ACCESS_FINE_LOCATION", "status": 3},
                {"permission_name": "ACCESS_BACKGROUND_LOCATION", "status": 3}
            ]
        })
    } else {
        json!({
            "conversation_id": conversation_id,
            "bot_id": bot_id,
            "last_section_id": section_id,
            "last_message_index": last_message_index,
            "local_permissions": [
                {"permission_name": "ACCESS_COARSE_LOCATION", "status": 3},
                {"permission_name": "ACCESS_FINE_LOCATION", "status": 3},
                {"permission_name": "ACCESS_BACKGROUND_LOCATION", "status": 3}
            ]
        })
    };

    let messages = json!([{
        "local_message_id": ids.local_message_id,
        "content_block": [{
            "block_type": 10000,
            "content": {
                "text_block": {
                    "text": text,
                    "icon_url": "",
                    "icon_url_dark": "",
                    "summary": ""
                },
                "pc_event_block": ""
            },
            "block_id": ids.block_id,
            "parent_id": "",
            "meta_info": [],
            "extra_info": {},
            "append_fields": []
        }],
        "message_status": 0
    }]);

    let task_param = json!({
        "action": 0,
        "thread_local_message_id": [ids.local_message_id],
        "project_id": "",
        "runtime_type": 1,
        "agent_task_param": {
            "runtime_type": 1,
            "folder_name": "",
            "device_name": "",
            "workspace": "",
            "local_app_id": "",
            "local_device_id": ""
        },
        "server_do_compare": true,
        "task_input_json": TASK_INPUT_JSON
    });

    let mut aggregate = json!({
        "mention_skill_list": "[]",
        "mention_plugin_list": "[]",
        "mention_ext": "[{}]",
        "mode_id": "3",
        "model_item_key": model_key,
        "agent_mode": "1",
        "reasoning_effort": reasoning_effort.to_string(),
        "provider_id": ""
    });

    let mut option = json!({
        "send_message_scene": "",
        "create_time_ms": now_ms,
        "collect_id": "",
        "is_audio": false,
        "answer_with_suggest": false,
        "agent_mode": 1,
        "tts_switch": false,
        "need_deep_think": 9,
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
        "general_task_param": task_param.clone(),
        "queue_client_state": {
            "queue_enabled": true,
            "queue_is_empty": true,
            "queue_submit_mode": 2
        },
        "recovery_option": {
            "is_recovery": false,
            "req_create_time_sec": now_sec,
            "append_sse_event_scene": 0
        },
        "message_storage_type": 0,
        "related_deleted_message_ids": {},
        "connector_info_list": [],
        "model_config": {
            "model_item_key": model_key,
            "model_extra_params": model_extra_params,
            "reasoning_effort": reasoning_effort
        },
        "aggregate_params": aggregate.clone()
    });

    let mut ext = json!({
        "general_task_param": task_param.to_string(),
        "use_deep_think": "9",
        "agent_mode": "1",
        "collection_id": "",
        "is_finish": "1",
        "commerce_credit_config_enable": "0"
    });

    if first_turn {
        let init_option = json!({"project_id": "", "need_ack_conversation": true});
        option["conversation_init_option"] = init_option.clone();
        option["conversation_init_ext"] = json!({
            "agent_task_param": agent_task_param().to_string(),
            "model_item_key": model_key,
            "reasoning_effort": reasoning_effort.to_string(),
            "mode_id": "3"
        });
        option["conversation_mode"] = json!(2);
        aggregate["conversation_mode"] = json!("2");
        option["aggregate_params"] = aggregate;
        ext["conversation_init_option"] = json!(init_option.to_string());
        ext["sub_conv_firstmet_type"] = json!("1");
    }

    json!({
        "client_meta": client_meta,
        "messages": messages,
        "option": option,
        "user_context": [],
        "ext": ext
    })
    .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ids() -> TurnIds {
        TurnIds {
            local_message_id: "msg-1".into(),
            attachment_block_id: "unused".into(),
            block_id: "blk-1".into(),
            unique_key: "uniq-1".into(),
        }
    }

    fn default_extra() -> Value {
        json!({"total_window_size": "256000"})
    }

    #[test]
    fn first_turn_uses_cloud_work_options() {
        let value: Value = serde_json::from_str(&build_body(
            "bot",
            "你好",
            "",
            "",
            None,
            1000,
            1,
            &ids(),
            "9",
            8,
            &default_extra(),
        ))
        .unwrap();
        assert_eq!(value["client_meta"]["conversation_id"], "");
        assert_eq!(value["client_meta"]["local_conversation_id"], "local_1000");
        assert_eq!(value["messages"].as_array().unwrap().len(), 1);
        assert_eq!(
            value["messages"][0]["content_block"][0]["block_type"],
            10000
        );
        assert_eq!(
            value["messages"][0]["content_block"][0]["content"]["text_block"]["text"],
            "你好"
        );
        let option = &value["option"];
        assert_eq!(option["agent_mode"], 1);
        assert_eq!(option["need_deep_think"], 9);
        assert_eq!(option["need_create_conversation"], true);
        assert_eq!(option["conversation_mode"], 2);
        assert_eq!(option["aggregate_params"]["conversation_mode"], "2");
        assert_eq!(option["aggregate_params"]["mode_id"], "3");
        assert_eq!(option["aggregate_params"]["model_item_key"], "9");
        assert_eq!(option["aggregate_params"]["agent_mode"], "1");
        assert_eq!(option["aggregate_params"]["reasoning_effort"], "8");
        assert_eq!(option["model_config"]["reasoning_effort"], 8);
        assert_eq!(option["general_task_param"]["runtime_type"], 1);
        assert_eq!(option["general_task_param"]["action"], 0);
        assert_eq!(
            option["general_task_param"]["thread_local_message_id"][0],
            "msg-1"
        );
        assert_eq!(
            option["conversation_init_option"]["need_ack_conversation"],
            true
        );
        assert_eq!(option["conversation_init_ext"]["mode_id"], "3");
        let init_param: Value = serde_json::from_str(
            option["conversation_init_ext"]["agent_task_param"]
                .as_str()
                .unwrap(),
        )
        .unwrap();
        assert_eq!(init_param["runtime_type"], 1);
        let task: Value =
            serde_json::from_str(value["ext"]["general_task_param"].as_str().unwrap()).unwrap();
        assert_eq!(task, option["general_task_param"]);
        assert_eq!(value["ext"]["agent_mode"], "1");
        assert_eq!(value["ext"]["sub_conv_firstmet_type"], "1");
    }

    #[test]
    fn continuation_carries_cursor_without_init_fields() {
        let value: Value = serde_json::from_str(&build_body(
            "bot",
            "pwd",
            "conv-1",
            "sec-1",
            Some(17),
            2000,
            2,
            &ids(),
            "9",
            8,
            &default_extra(),
        ))
        .unwrap();
        assert_eq!(value["client_meta"]["conversation_id"], "conv-1");
        assert_eq!(value["client_meta"]["last_section_id"], "sec-1");
        assert_eq!(value["client_meta"]["last_message_index"], 17);
        assert!(value["client_meta"].get("local_conversation_id").is_none());
        let option = &value["option"];
        assert_eq!(option["need_create_conversation"], false);
        assert!(option.get("conversation_init_option").is_none());
        assert!(option.get("conversation_init_ext").is_none());
        assert!(option.get("conversation_mode").is_none());
        assert!(option["aggregate_params"]
            .get("conversation_mode")
            .is_none());
        assert!(value["ext"].get("sub_conv_firstmet_type").is_none());
        assert!(value["ext"].get("conversation_init_option").is_none());
        assert_eq!(option["general_task_param"]["runtime_type"], 1);
        assert_eq!(
            value["ext"]["general_task_param"].as_str().unwrap(),
            option["general_task_param"].to_string()
        );
    }

    #[test]
    fn work_body_never_carries_nibchat_tool_protocol() {
        let raw = build_body(
            "bot",
            "只回复收到",
            "",
            "",
            None,
            1,
            1,
            &ids(),
            "9",
            8,
            &default_extra(),
        );
        assert!(!raw.contains("nibchat-tool"));
        assert!(!raw.contains("memory_save"));
        let value: Value = serde_json::from_str(&raw).unwrap();
        assert_eq!(value["user_context"], json!([]));
        assert!(value["messages"][0].get("tool_calls").is_none());
    }

    #[test]
    fn selected_model_and_effort_flow_into_every_request_section() {
        let extra = json!({"memory_profile": "300k_230", "total_window_size": "300000"});
        let value: Value = serde_json::from_str(&build_body(
            "bot",
            "测试",
            "",
            "",
            None,
            1000,
            1,
            &ids(),
            "person-deepseek-v4-1-flash-261017",
            7,
            &extra,
        ))
        .unwrap();
        let option = &value["option"];
        assert_eq!(
            option["model_config"]["model_item_key"],
            "person-deepseek-v4-1-flash-261017"
        );
        assert_eq!(option["model_config"]["model_extra_params"], extra);
        assert_eq!(option["model_config"]["reasoning_effort"], 7);
        assert_eq!(
            option["aggregate_params"]["model_item_key"],
            "person-deepseek-v4-1-flash-261017"
        );
        assert_eq!(option["aggregate_params"]["reasoning_effort"], "7");
        assert_eq!(
            option["conversation_init_ext"]["model_item_key"],
            "person-deepseek-v4-1-flash-261017"
        );
        assert_eq!(option["conversation_init_ext"]["reasoning_effort"], "7");
        assert_eq!(option["agent_mode"], 1);
        assert_eq!(option["need_deep_think"], 9);
    }
}
