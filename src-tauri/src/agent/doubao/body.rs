use serde_json::{json, Value};

use super::upload::{Kind, UploadBatch, Uploaded};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Mode {
    #[default]
    Fast,
    Expert,
}

impl Mode {
    pub fn need_deep_think(self) -> i32 {
        match self {
            Mode::Fast => 0,
            Mode::Expert => 3,
        }
    }

    pub fn model_item_key(self) -> &'static str {
        match self {
            Mode::Fast => "0",
            Mode::Expert => "3",
        }
    }

    pub fn use_deep_think(self) -> &'static str {
        match self {
            Mode::Fast => "0",
            Mode::Expert => "3",
        }
    }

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

pub struct TurnIds {
    pub local_message_id: String,
    pub block_id: String,
    /// 附件消息（block_type 10052）自己的 block_id。有附件时才会用到。
    pub attachment_block_id: String,
    pub unique_key: String,
}

impl TurnIds {
    pub fn fresh() -> Self {
        Self {
            local_message_id: crate::agent::doubao::util::uuid4(),
            block_id: crate::agent::doubao::util::uuid4(),
            attachment_block_id: crate::agent::doubao::util::uuid4(),
            unique_key: crate::agent::doubao::util::uuid4(),
        }
    }
}

pub struct Turn<'a> {
    pub bot_id: &'a str,
    pub text: &'a str,

    pub conversation_id: &'a str,
    pub section_id: &'a str,
    pub last_message_index: Option<i64>,
    pub mode: Mode,
    /// 选中的技能 `skill_type`（音乐生成 = 9、图片生成 = 3）。None 表示普通对话。
    pub skill: Option<u16>,
    /// 图片生成用的模型名，例如 `Seedream 5.0 Flash`。其它技能忽略。
    pub image_model: Option<&'a str>,
    pub now_ms: u64,
    pub now_sec: u64,
}

/// 图片生成默认模型。和豆包网页版一致，用户可以在技能菜单里换。
pub const DEFAULT_IMAGE_MODEL: &str = "Seedream 5.0 Flash";

/// 技能对应的 `chat_ability.ability_type`（音乐专用）。
fn ability_type(skill: u16) -> Option<u16> {
    match skill {
        9 => Some(2005),
        _ => None,
    }
}

/// 技能的结构化参数。六个字段都允许留空，让模型从自然语言里解析。
fn skill_variables() -> serde_json::Value {
    json!({
        "theme": "",
        "generation_type": "",
        "mood": "",
        "genre": "",
        "gender": "",
        "lyric": "",
    })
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

/// 单个附件在 `attachment_block.attachments` 里的形状。
///
/// 图片与文档是两套互斥字段：图片 `type:1` + `image{...}` + `parse_state:0`；
/// 文档 `type:3` + `file{...}` + `parse_state:1`。
/// 注意文档的 `file.file_type` 是 0，不是 pre_handle 里的 1/2——两套编号。
fn attachment_item(item: &Uploaded) -> Value {
    match item.kind {
        Kind::Image => {
            let image = item.image.clone().unwrap_or_default();
            json!({
                "type": Kind::Image.attachment_type(),
                "identifier": item.identifier,
                "image": {
                    "name": item.name,
                    "uri": item.store_uri,
                    "image_ori": {
                        "url": "",
                        "width": image.width,
                        "height": image.height,
                        "format": image.format,
                        "url_formats": {},
                    },
                },
                "parse_state": 0,
                "review_state": 1,
                "upload_status": 1,
                "progress": 100,
                "src": "",
            })
        }
        Kind::Document => json!({
            "type": Kind::Document.attachment_type(),
            "identifier": item.identifier,
            "file": {
                "uri": item.store_uri,
                "url": "",
                "file_type": 0,
                "name": item.name,
                "size": item.size,
            },
            "parse_state": 1,
            "review_state": 1,
            "upload_status": 1,
            "progress": 100,
            "src": "",
        }),
    }
}

/// 附件消息：`block_type: 10052`，整条消息只为承载附件。
///
/// 它的 `local_message_id` 必须复用 `UploadBatch.local_message_id`——那是 pre_handle
/// 用过的同一个值，两边对不上服务端就认不出这些文件已经预处理过了。
fn attachment_message(batch: &UploadBatch, block_id: &str) -> Value {
    json!({
        "local_message_id": batch.local_message_id,
        "content_block": [{
            "block_type": 10052,
            "content": {
                "attachment_block": {
                    "attachments": batch.items.iter().map(attachment_item).collect::<Vec<Value>>(),
                },
                "pc_event_block": "",
            },
            "block_id": block_id,
            "parent_id": "",
            "meta_info": [],
            "extra_info": {},
            "append_fields": [],
        }],
        "message_status": 0,
    })
}

pub fn build_body(turn: &Turn, ids: &TurnIds, attachments: &UploadBatch) -> String {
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

    // 有附件时 messages 是两条：附件消息在前、文本消息在后（抓包确认的顺序）。
    // 没有附件时保持原来的一条，避免给纯文本链路引入任何形状变化。
    let mut messages: Vec<Value> = Vec::new();
    if !attachments.is_empty() {
        messages.push(attachment_message(attachments, &ids.attachment_block_id));
    }
    messages.push(json!({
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
    }));

    // collect_id 与 ext.collection_id 是真 uuid，且**两处同值**。
    // 以前这里都是空串，抓包显示真实流量从不发空串。
    let collection_id = crate::agent::doubao::util::uuid4();

    let mut option = json!({
        "send_message_scene": "",
        "create_time_ms": turn.now_ms,
        "collect_id": collection_id.clone(),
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
        // 与 option.collect_id 同一个值。
        "collection_id": collection_id,
        "is_finish": "1",
        "commerce_credit_config_enable": "0",
    });
    if first_turn {
        ext["sub_conv_firstmet_type"] = json!("1");
        ext["conversation_init_option"] = json!("{\"need_ack_conversation\":true}");
    }

    let mut body = json!({
        "client_meta": client_meta,
        "messages": messages,
        "option": option,
        "user_context": [],
        "ext": ext,
    });

    // 技能请求：`input_skill` 是字符串形式的 JSON，`chat_ability.ability_param`
    // 里的 `instruction` 又是一层转义 JSON——网页版真实流量就这样两层嵌套，
    // 照抄才能被服务端认成「技能调用」而不是普通对话。
    //
    // 图片（3）和音乐（9）的结构互不兼容：
    //   音乐   ability_type 2005，参数塞在 instruction，另需 ext.input_skill
    //   图片   ability_type 3，再套一层 ability_param（内层 ability_type 1），不发 input_skill
    if let Some(skill) = turn.skill {
        if skill == 3 {
            let model = turn.image_model.unwrap_or(DEFAULT_IMAGE_MODEL);
            body["chat_ability"] = json!({
                "ability_type": 3,
                "ability_param": json!({
                    "ability_param": {
                        "model": model,
                        "ratio": "auto",
                        "input_box_content": {
                            // 服务端按这个字段理解「要画什么」。
                            "user_input_content": turn.text,
                            "reply_message_format": "生成图片：%s",
                        },
                    },
                    "ability_type": 1,
                })
                .to_string(),
            });
        } else {
            let variables = skill_variables();
            body["ext"]["input_skill"] = json!(
                json!({
                    "skill_id": skill.to_string(),
                    "skill_type": skill,
                    "variables": variables,
                })
                .to_string()
            );
            if let Some(kind) = ability_type(skill) {
                body["chat_ability"] = json!({
                    "ability_type": kind,
                    "ability_param": json!({
                        "key": "",
                        "instruction_type": 1,
                        "instruction": variables.to_string(),
                    })
                    .to_string(),
                });
            }
        }
    }

    body.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::upload::ImageMeta;

    fn ids() -> TurnIds {
        TurnIds {
            local_message_id: "msg-1".into(),
            block_id: "blk-1".into(),
            attachment_block_id: "blk-att-1".into(),
            unique_key: "uniq-1".into(),
        }
    }

    /// 无附件的批次：用来把「纯文本链路形状不变」这件事钉住。
    fn none() -> UploadBatch {
        UploadBatch::default()
    }

    fn first_turn() -> Turn<'static> {
        Turn {
            bot_id: "bot",
            text: "你好",
            conversation_id: "",
            section_id: "",
            last_message_index: None,
            mode: Mode::Fast,
            skill: None,
            image_model: None,
            now_ms: 1_700_000_000_000,
            now_sec: 1_700_000_000,
        }
    }

    fn batch_with(items: Vec<Uploaded>) -> UploadBatch {
        UploadBatch {
            local_message_id: "att-msg-1".into(),
            items,
        }
    }

    fn image_item() -> Uploaded {
        Uploaded {
            kind: Kind::Image,
            name: "shot.png".into(),
            identifier: "id-img".into(),
            store_uri: "tos-cn-i-a9rns2rl98/a.png".into(),
            size: 68,
            image: Some(ImageMeta {
                width: 540,
                height: 666,
                format: "png".into(),
            }),
        }
    }

    fn document_item() -> Uploaded {
        Uploaded {
            kind: Kind::Document,
            name: "notes.txt".into(),
            identifier: "id-doc".into(),
            store_uri: "tos-cn-i-ik7evvg4ik/b.txt".into(),
            size: 194,
            image: None,
        }
    }

    #[test]
    fn text_lands_in_the_only_message() {
        let body = build_body(&first_turn(), &ids(), &none());
        let value: serde_json::Value = serde_json::from_str(&body).unwrap();
        let messages = value["messages"].as_array().unwrap();
        assert_eq!(messages.len(), 1, "无附件时协议只发一条新消息");
        assert_eq!(messages[0]["content_block"][0]["block_type"], 10000);
        assert_eq!(
            messages[0]["content_block"][0]["content"]["text_block"]["text"],
            "你好"
        );
    }

    #[test]
    fn first_turn_asks_server_to_create_conversation() {
        let value: serde_json::Value =
            serde_json::from_str(&build_body(&first_turn(), &ids(), &none())).unwrap();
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
        let value: serde_json::Value =
            serde_json::from_str(&build_body(&turn, &ids(), &none())).unwrap();
        assert_eq!(value["option"]["need_create_conversation"], false);
        assert_eq!(value["client_meta"]["conversation_id"], "conv-9");
        assert_eq!(value["client_meta"]["last_section_id"], "sec-9");
        assert_eq!(value["client_meta"]["last_message_index"], 7);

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
        let value: serde_json::Value =
            serde_json::from_str(&build_body(&turn, &ids(), &none())).unwrap();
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
    fn attachments_add_a_second_message_before_the_text_one() {
        let batch = batch_with(vec![document_item()]);
        let value: serde_json::Value =
            serde_json::from_str(&build_body(&first_turn(), &ids(), &batch)).unwrap();
        let messages = value["messages"].as_array().unwrap();

        assert_eq!(messages.len(), 2, "有附件时是两条消息");
        // 附件在前、文本在后（抓包确认的顺序）
        assert_eq!(messages[0]["content_block"][0]["block_type"], 10052);
        assert_eq!(messages[1]["content_block"][0]["block_type"], 10000);
        assert_eq!(
            messages[1]["content_block"][0]["content"]["text_block"]["text"],
            "你好"
        );
    }

    #[test]
    fn attachment_message_reuses_the_upload_local_message_id() {
        let batch = batch_with(vec![document_item()]);
        let value: serde_json::Value =
            serde_json::from_str(&build_body(&first_turn(), &ids(), &batch)).unwrap();
        // 必须复用 pre_handle 用过的那个 id，否则服务端对不上预处理过的文件。
        assert_eq!(value["messages"][0]["local_message_id"], "att-msg-1");
        assert_eq!(value["messages"][0]["content_block"][0]["block_id"], "blk-att-1");
    }

    #[test]
    fn document_attachment_uses_file_shape() {
        let batch = batch_with(vec![document_item()]);
        let value: serde_json::Value =
            serde_json::from_str(&build_body(&first_turn(), &ids(), &batch)).unwrap();
        let item = &value["messages"][0]["content_block"][0]["content"]["attachment_block"]
            ["attachments"][0];

        assert_eq!(item["type"], 3, "文档在 attachment_block 里是 type 3");
        assert_eq!(item["identifier"], "id-doc");
        assert_eq!(item["file"]["uri"], "tos-cn-i-ik7evvg4ik/b.txt");
        assert_eq!(item["file"]["name"], "notes.txt");
        assert_eq!(item["file"]["size"], 194);
        // 这里是 0，与 pre_handle 的 file_type(1/2) 不是同一套编号。
        assert_eq!(item["file"]["file_type"], 0);
        assert_eq!(item["parse_state"], 1);
        assert_eq!(item["review_state"], 1);
        assert_eq!(item["upload_status"], 1);
        assert_eq!(item["progress"], 100);
        assert_eq!(item["src"], "");
        assert!(item.get("image").is_none(), "文档不该带 image 字段");
    }

    #[test]
    fn image_attachment_uses_image_shape_with_real_dimensions() {
        let batch = batch_with(vec![image_item()]);
        let value: serde_json::Value =
            serde_json::from_str(&build_body(&first_turn(), &ids(), &batch)).unwrap();
        let item = &value["messages"][0]["content_block"][0]["content"]["attachment_block"]
            ["attachments"][0];

        assert_eq!(item["type"], 1, "图片在 attachment_block 里是 type 1");
        assert_eq!(item["identifier"], "id-img");
        assert_eq!(item["image"]["name"], "shot.png");
        assert_eq!(item["image"]["uri"], "tos-cn-i-a9rns2rl98/a.png");
        // 宽高来自 CommitImageUpload 的 PluginResult
        assert_eq!(item["image"]["image_ori"]["width"], 540);
        assert_eq!(item["image"]["image_ori"]["height"], 666);
        assert_eq!(item["image"]["image_ori"]["format"], "png");
        assert_eq!(item["image"]["image_ori"]["url"], "");
        assert_eq!(item["parse_state"], 0, "图片的 parse_state 是 0，文档才是 1");
        assert!(item.get("file").is_none(), "图片不该带 file 字段");
    }

    #[test]
    fn mixed_attachments_keep_their_order() {
        let batch = batch_with(vec![image_item(), document_item()]);
        let value: serde_json::Value =
            serde_json::from_str(&build_body(&first_turn(), &ids(), &batch)).unwrap();
        let list = value["messages"][0]["content_block"][0]["content"]["attachment_block"]
            ["attachments"]
            .as_array()
            .unwrap();
        assert_eq!(list.len(), 2);
        assert_eq!(list[0]["type"], 1);
        assert_eq!(list[1]["type"], 3);
    }

    #[test]
    fn collect_id_and_collection_id_are_the_same_real_uuid() {
        let value: serde_json::Value =
            serde_json::from_str(&build_body(&first_turn(), &ids(), &none())).unwrap();
        let collect = value["option"]["collect_id"].as_str().unwrap();
        let collection = value["ext"]["collection_id"].as_str().unwrap();

        assert!(!collect.is_empty(), "真实流量从不发空串");
        assert_eq!(collect, collection, "两处必须同值");
        assert_eq!(collect.len(), 36, "应该是 uuid 形状");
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
