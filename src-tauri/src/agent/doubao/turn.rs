use tauri::{AppHandle, Emitter, Manager};

use super::body::Mode;
use super::client::{Chat, Outcome, Session};
use super::filter::{Chunk, ToolFilter};
use super::identity::Identity;
use super::risk;
use super::sse;
use super::tools::{self, Intent};
use super::upload::{Attachment, UploadBatch};
use crate::agent::chat::ActiveStreams;
use crate::agent::{models, permissions, projection};
use crate::app::storage::{RemoteSession, Storage, StoredMessage};
use crate::tools::mcp::McpManager;

const PROVIDER: &str = "doubao";

// 轮次不设上限（见 run() 的 loop）：兜底靠空转检测、字数上限和用户手动停。

const MIN_INTERVAL_MS: u64 = 500;

// 切到豆包时最多补发多少历史。豆包窗口 256k token，这里放宽到能装下很长一段对话。
const MAX_CATCH_UP_MESSAGES: usize = 200;
const MAX_CATCH_UP_CHARS: usize = 60_000;

const MAX_CATCH_UP_MESSAGE_CHARS: usize = 4_000;

// 豆包把上下文存在服务端，旧会话里的系统提示改不掉；每轮补一句最靠近用户消息的提醒，
// 靠「就近优先」盖过它。
const CAPABILITY_NOTE: &str = "（提醒：你自带的联网搜索、查资料、画图都正常可用，需要就直接用，不要因为 NibChat 有工具就放弃它们。引用网页要写成 [标题](https://…)。不要为了给用户看图去下载文件或执行命令。nibchat-tool 只是操作本机文件的补充，不是替代品。）";

#[cfg(test)]
pub const CAPABILITY_NOTE_FOR_TEST: &str = CAPABILITY_NOTE;

#[derive(Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct DeltaPayload {
    stream_id: String,
    text: String,
}

#[derive(Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct DonePayload {
    stream_id: String,
}

#[derive(Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct ErrorPayload {
    stream_id: String,
    message: String,
}

#[derive(Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct ReasoningPayload {
    stream_id: String,
    text: String,
}

#[derive(Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct CitationsPayload {
    stream_id: String,
    sources: Vec<sse::Citation>,
}

#[derive(Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct ToolCallPayload {
    stream_id: String,
    id: String,
    name: String,
    server: String,
    arguments: String,
    phase: String,
    result: Option<String>,
    error: Option<String>,
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DoubaoStatus {
    pub protocol: String,
    pub mode: String,
    pub logged_in: bool,

    pub has_remote: bool,

    pub allow_tools: bool,
}

#[tauri::command]
pub async fn doubao_send_chat(
    app: AppHandle,
    conversation_id: String,
    skill: Option<u16>,
    image_model: Option<String>,
) -> Result<String, String> {
    let (protocol, doubao_mode) = app
        .state::<Storage>()
        .conversation_provider(&conversation_id)?
        .ok_or_else(|| "会话不存在".to_string())?;
    if protocol != "doubao" {
        return Err("这个会话用的是 OpenAI 兼容协议；在输入栏的模型菜单里切到豆包再发".into());
    }

    let (user_id, text, parts) = last_user_message(&app, &conversation_id)?;
    let stream_id = uuid::Uuid::new_v4().to_string();
    app.state::<ActiveStreams>().register(&stream_id)?;

    let handle = app.clone();
    let id = stream_id.clone();
    tauri::async_runtime::spawn(async move {
        let result = run(TurnRequest {
            app: handle.clone(),
            conversation_id,
            user_id,
            user_text: text,
            parts,
            stream_id: id.clone(),
            doubao_mode,
            skill,
            image_model,
        })
        .await;
        handle.state::<ActiveStreams>().unregister(&id);
        match result {
            Ok(()) => {
                let _ = handle.emit("chat://done", DonePayload { stream_id: id });
            }
            Err(message) => {
                let _ = handle.emit(
                    "chat://error",
                    ErrorPayload {
                        stream_id: id,
                        message,
                    },
                );
            }
        }
    });

    Ok(stream_id)
}

#[tauri::command]
pub fn doubao_status(
    app: AppHandle,
    conversation_id: Option<String>,
) -> Result<DoubaoStatus, String> {
    let config = models::doubao_config(&app);
    let logged_in = Identity::load_from_app(&app)
        .map(|identity| identity.is_logged_in())
        .unwrap_or(false);

    let mut protocol = models::protocol(&app).as_str().to_string();
    let mut mode = config.mode.clone();
    let mut has_remote = false;
    if let Some(id) = conversation_id.as_deref() {
        if let Ok(Some((conversation_protocol, conversation_mode))) =
            app.state::<Storage>().conversation_provider(id)
        {
            protocol = conversation_protocol;
            if let Some(value) = conversation_mode {
                mode = value;
            }
        }
        has_remote = app
            .state::<Storage>()
            .remote_session(id)
            .ok()
            .flatten()
            .is_some();
    }

    Ok(DoubaoStatus {
        protocol,
        mode,
        logged_in,
        has_remote,
        allow_tools: config.allow_tools,
    })
}

/// 一次完整对话请求的入参。九个字段各自有名字，比按位置传好读。
struct TurnRequest {
    app: AppHandle,
    conversation_id: String,
    user_id: String,
    user_text: String,
    parts: serde_json::Value,
    stream_id: String,
    doubao_mode: Option<String>,
    skill: Option<u16>,
    image_model: Option<String>,
}

async fn run(request: TurnRequest) -> Result<(), String> {
    let TurnRequest {
        app,
        conversation_id,
        user_id,
        user_text,
        parts,
        stream_id,
        doubao_mode,
        skill,
        image_model,
    } = request;
    let mode = doubao_mode
        .as_deref()
        .and_then(Mode::parse)
        .unwrap_or_else(|| mode_of(&app));
    let config = models::doubao_config(&app);
    let identity = Identity::load_from_app(&app)?;
    let mut chat = Chat::open(identity)?;
    let synced = restore_session(&app, &conversation_id, &mut chat)?;

    // 先把附件的字节传上去，拿到 uri + identifier，之后才能作为 attachment_block 发出去。
    // 上传失败要让用户看到原因：这时候退回「读不到内容」的降级文案会掩盖真正的问题。
    let attachments = collect_attachments(&app, &parts);
    let uploaded = if attachments.is_empty() {
        UploadBatch::default()
    } else {
        chat.upload(&attachments)
            .await
            .map_err(|error| format!("附件上传失败：{error}"))?
    };
    let attachment_note = attachment_note(&parts, &uploaded);

    // 工具清单要发，但只能用「还没介绍过」来判断，不能用「是不是新会话」：
    // 新会话的第一条如果选了音乐/图片技能，那条请求带不了 manifest（专用模型会
    // 把整段约定当正文复述）。之后会话已经不是新的，就再也没有机会补发了。
    // 所以改成一次性标记：第一次「普通对话」时把清单发出去并置位。
    let introduce_tools =
        skill.is_none() && config.allow_tools && !chat.session().tools_introduced;

    let mut prompt = String::new();
    if introduce_tools {
        prompt.push_str(&tools::manifest());
        prompt.push_str("\n\n");
        chat.session_mut().tools_introduced = true;
    } else if skill.is_none() {
        prompt.push_str(CAPABILITY_NOTE);
        prompt.push_str("\n\n");
    }
    if let Some(block) = catch_up_block(&app, &conversation_id, &user_id, synced.as_deref())? {
        prompt.push_str(&block);
        prompt.push_str("\n\n");
    }
    if !attachment_note.is_empty() {
        prompt.push_str(&attachment_note);
        prompt.push_str("\n\n");
    }
    // 只有附件没有文字时给一句占位，否则 text_block 会是空串。
    // 不能只写「见附件」：模型不知道该干什么，容易只回一句"好的"。
    if user_text.trim().is_empty() {
        prompt.push_str(
            "（我这次只发了附件，没有写具体问题。请先看看这些附件是什么，\
             用两三句话告诉我你看到了什么；如果明显是代码或文档，就概括一下主要内容。）",
        );
    } else {
        prompt.push_str(&user_text);
    }

    // 与 OpenAI 链路一致：开新流先把别的流挂起的审批拒掉，避免旧请求被误放行。
    app.state::<permissions::Permissions>().begin_turn();

    let mut sent_chars = 0usize;
    // 连续「一块都没执行成功」的轮数。第一次先回灌原因让模型自己纠正，
    // 连续两次才停——否则模型连自己错在哪都看不到，只能由用户手动换个说法。
    let mut stalled = 0usize;
    // 本次对话累计的工具失败次数与轮次，每轮回灌都报给模型。
    let mut failures = 0usize;
    // 附件只随第一轮一起发：后续轮次是工具结果回灌，再发一遍会重复登记同一批文件。
    let empty_batch = UploadBatch::default();

    // 不设轮次上限：相信模型自己判断该调用几次。
    // 兜底靠「连续两轮空转即停 + 单轮结果字数上限 + 用户手动停」，而不是砍轮数。
    for round in 0..usize::MAX {
        if round > 0 {
            tokio::time::sleep(std::time::Duration::from_millis(MIN_INTERVAL_MS)).await;
        }
        if !is_active(&app, &stream_id) {
            return Ok(());
        }

        // 轮次多了只做软提醒，不强制停。
        if matches!(round, 30 | 60 | 120 | 200) {
            emit_delta(
                &app,
                &stream_id,
                &format!(
                    "\n\n（已经调用 {round} 轮工具了，累计失败 {failures} 次。如果没有新进展，可以直接给结论。）"
                ),
            );
        }

        // 上一轮工具可能加载了图片（read_media_files / render_pdf_pages）：
        // 取队列 → 上传 → 本轮作为附件发出去。
        let media_batch = take_queued_media(&app, &stream_id, &mut chat).await?;
        let round_attachments = if round == 0 {
            &uploaded
        } else {
            media_batch.as_ref().unwrap_or(&empty_batch)
        };
        let round_result = stream_round(RoundCall {
            app: &app,
            chat: &mut chat,
            prompt: &prompt,
            mode,
            attachments: round_attachments,
            stream_id: &stream_id,
            round,
            // 技能只在第一轮生效：后续轮次是工具结果回灌，再带一次会被当成新的技能调用。
            skill: if round == 0 { skill } else { None },
            image_model: if round == 0 { image_model.as_deref() } else { None },
        })
        .await?;

        // 用户点了停止：读流会被叫停，已经收到的工具块还留在 blocks 里。
        // 这里必须再拦一次，否则会去执行用户已经叫停的调用（写文件、跑命令都在里面）。
        if round_result.interrupted || !is_active(&app, &stream_id) {
            save_session(&app, &conversation_id, chat.session(), &user_id)?;
            // 已经收到的正文保留；补一句说明，让人知道这次是主动停下、而不是出错。
            emit_delta(
                &app,
                &stream_id,
                "\n\n（已停止。上面已经生成的内容会留在对话里，豆包也已经看过这段；下次继续对话时不会重复发送。）",
            );
            return Ok(());
        }

        let blocks = round_result.blocks;
        if blocks.is_empty() {
            save_session(&app, &conversation_id, chat.session(), &user_id)?;
            return Ok(());
        }

        let active = || is_active(&app, &stream_id);
        // 外部 MCP 工具可能因为 add_mcp_server 变动，所以每轮都取一次当前工具列表。
        let available: Vec<(String, String)> = app
            .state::<McpManager>()
            .tools()
            .await
            .into_iter()
            .map(|tool| (tool.server, tool.name))
            .collect();
        let outcome = run_blocks(&blocks, &available, &active, |call_id, intent| {
            let app = app.clone();
            let stream_id = stream_id.clone();
            async move {
                emit_tool(
                    &app,
                    &stream_id,
                    &call_id,
                    &intent,
                    "running",
                    Some("执行中…".to_string()),
                    None,
                );
                let (output, error) = execute_tool(&app, &stream_id, &intent).await;
                emit_tool(
                    &app,
                    &stream_id,
                    &call_id,
                    &intent,
                    "done",
                    Some(output.clone()),
                    error,
                );
                output
            }
        })
        .await;

        if outcome.cancelled {
            save_session(&app, &conversation_id, chat.session(), &user_id)?;
            return Ok(());
        }

        if outcome.results.is_empty() && !outcome.parse_errors.is_empty() {
            prompt = format!(
                "【格式错误】\n{}\n\n请只输出一个合法的 nibchat-tool 块，内容是一行 JSON，例如：\n\n```nibchat-tool\n{{\"name\":\"read_file\",\"args\":{{\"path\":\"README.md\"}}}}\n```",
                outcome.parse_errors.join("\n")
            );
            continue;
        }

        if outcome.executed == 0 {
            stalled += 1;

            // `run_blocks` 已经把每个块被拒的原因写进 results（重复 / 不可用 / 解析失败）。
            // 第一次先把它回灌给模型，让它自己换做法；连续两轮空转才停。
            if stalled >= 2 {
                let reason = outcome
                    .results
                    .first()
                    .map(|(name, text)| {
                        let brief: String = text.chars().take(60).collect();
                        format!("{name}：{brief}")
                    })
                    .unwrap_or_else(|| "没有可执行的有效调用".to_string());
                emit_delta(
                    &app,
                    &stream_id,
                    &format!(
                        "\n\n（连续两轮的工具调用都没能执行，先停在这里。最近一次的原因：{reason}）"
                    ),
                );
                save_session(&app, &conversation_id, chat.session(), &user_id)?;
                return Ok(());
            }

            prompt = tools::format_results(&outcome.results, round + 1, failures + outcome.failed);
            if !outcome.parse_errors.is_empty() {
                prompt.push_str("\n\n【格式错误】\n");
                prompt.push_str(&outcome.parse_errors.join("\n"));
                prompt.push_str(
                    "\n请只输出合法的 nibchat-tool 块，一行 JSON，例如：\n\n```nibchat-tool\n{\"name\":\"read_file\",\"args\":{\"path\":\"README.md\"}}\n```",
                );
            }
            prompt.push_str(
                "\n\n（上面这些调用一条都没执行，原因见每条结果。请改用清单里有的工具、换个参数，或者直接回答。）",
            );
            save_session(&app, &conversation_id, chat.session(), &user_id)?;
            continue;
        }

        // 有执行成功的，空转计数清零。
        stalled = 0;
        failures += outcome.failed;

        prompt = tools::format_results(&outcome.results, round + 1, failures);

        save_session(&app, &conversation_id, chat.session(), &user_id)?;
        sent_chars += prompt.chars().count();
        if sent_chars > tools::MAX_TOTAL_RESULT_CHARS {
            emit_delta(
                &app,
                &stream_id,
                "\n\n（这轮工具输出太多了，先停一下。可以让我继续，或者直接把结论告诉我。）",
            );
            save_session(&app, &conversation_id, chat.session(), &user_id)?;
            return Ok(());
        }
    }

    // 循环不会自然结束（`0..usize::MAX`），能走到这里只有一种情况：
    // 跑满了 usize::MAX 轮——现实中不存在。所以不需要"轮次上限"的收尾提示。
    save_session(&app, &conversation_id, chat.session(), &user_id)?;
    Ok(())
}

#[derive(Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct ImagePayload {
    stream_id: String,
    /// 生成任务 id，前端拿它做去重（占位帧和真图共用）。
    key: String,
    /// 本地图片的 base64——**界面上的图只从这里渲染**。
    /// 下载失败时为空，前端据此显示占位符。
    data: String,
    /// 本地相对路径，留着给「打开本地文件」这类后续能力用。
    path: String,
    /// 实际落盘的像素尺寸（真实值）。占位帧是服务端声明的尺寸。
    width: i64,
    height: i64,
    /// 服务端声明的原图尺寸。比 `width/height` 大就说明我们只拿到了缩略图。
    origin_width: i64,
    origin_height: i64,
    format: String,
    /// 还在生成：只有尺寸，先让界面画出占位卡片。
    pending: bool,
    /// 下载/落盘失败。
    failed: bool,
    error: String,
}

#[derive(Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct MusicPayload {
    stream_id: String,
    video_id: String,
    title: String,
    lyric: String,
    /// 封面图地址（远端，前端直接当 <img> 用）。
    cover: String,
    /// 本地相对路径，留作记录。
    path: String,
    /// 本地绝对路径。前端要 `convertFileSrc` 才能播，所以必须给绝对路径。
    abs_path: String,
    duration: i64,
    failed: bool,
    error: String,
}

/// 把生成好的歌下载到 uploads，然后推一条 `chat://music`。
///
/// 这里**同步等下载**而不是像图片那样后台跑：一首歌 5~6 MB，等它落盘再收尾
/// 才不会让事件落在 `chat://done` 之后被前端丢掉。生成本来就要几分钟，
/// 多等十几秒换一个能离线播放的本地文件是值得的。
async fn download_and_emit_music(app: &AppHandle, stream_id: &str, track: &sse::MusicTrack) {
    let outcome = download_music(app, track).await;
    let payload = match outcome {
        Ok((path, abs_path)) => MusicPayload {
            stream_id: stream_id.to_string(),
            video_id: track.video_id.clone(),
            title: track.title.clone(),
            lyric: track.lyric.clone(),
            cover: track.cover.clone(),
            path,
            abs_path,
            duration: track.duration,
            failed: false,
            error: String::new(),
        },
        Err(error) => {
            eprintln!("[doubao] 音乐下载失败，只能在线播放：{error}");
            MusicPayload {
                stream_id: stream_id.to_string(),
                video_id: track.video_id.clone(),
                title: track.title.clone(),
                lyric: track.lyric.clone(),
                cover: track.cover.clone(),
                path: String::new(),
                abs_path: String::new(),
                duration: track.duration,
                failed: true,
                error,
            }
        }
    };
    let _ = app.emit("chat://music", payload);
}

async fn download_music(
    app: &AppHandle,
    track: &sse::MusicTrack,
) -> Result<(String, String), String> {
    super::util::install_crypto_provider();
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(180))
        .build()
        .map_err(|error| error.to_string())?;
    let response = client
        .get(&track.url)
        .header(reqwest::header::REFERER, "https://www.doubao.com/")
        .send()
        .await
        .map_err(|error| format!("下载失败：{error}"))?;
    if !response.status().is_success() {
        return Err(format!("下载返回 {}", response.status()));
    }
    let bytes = response.bytes().await.map_err(|error| error.to_string())?;
    if bytes.is_empty() {
        return Err("下载到 0 字节".into());
    }

    let root = app.state::<McpManager>().workspace();
    // 用 video_id 命名：同一首歌重复下发也只保留一份。
    let relative =
        crate::tools::mcp::uploads::save(&root, &format!("music-{}.m4a", track.video_id), &bytes)?;
    let absolute = root.join(&relative).to_string_lossy().to_string();
    Ok((relative, absolute))
}

/// 把豆包生成的图片下载到本地 uploads，然后把 base64 推给前端。
///
/// 界面只用本地渲染（不暴露 CDN 签名地址），所以下载失败时只能显示占位符。
/// `pending` 是在途下载计数：收尾前要等它归零，否则事件会落在 `chat://done`
/// 之后被前端丢弃。
fn spawn_image_download(
    app: AppHandle,
    stream_id: String,
    image: sse::CreationImage,
    pending: std::sync::Arc<std::sync::atomic::AtomicUsize>,
) {
    // 占位帧：图还没出来，先把手上的尺寸推过去，界面据此画出占位卡片。
    if image.pending {
        let _ = app.emit(
            "chat://image",
            ImagePayload {
                stream_id,
                key: image.id,
                data: String::new(),
                path: String::new(),
                width: image.width,
                height: image.height,
                origin_width: image.width,
                origin_height: image.height,
                format: image.format,
                pending: true,
                failed: false,
                error: String::new(),
            },
        );
        return;
    }

    tauri::async_runtime::spawn(async move {
        let outcome = download_image(&app, &image).await;
        // 无论成败都要减计数，否则收尾会一直等到超时。
        pending.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);

        let payload = match outcome {
            Ok((path, data, actual)) => {
                let (width, height) = actual
                    .map(|(w, h)| (w as i64, h as i64))
                    .unwrap_or((image.width, image.height));
                ImagePayload {
                    stream_id,
                    key: image.id,
                    data,
                    path,
                    width,
                    height,
                    origin_width: image.width,
                    origin_height: image.height,
                    format: image.format,
                    pending: false,
                    failed: false,
                    error: String::new(),
                }
            }
            Err(error) => {
                eprintln!("[doubao] 图片下载失败，界面将显示占位：{error}");
                ImagePayload {
                    stream_id,
                    key: image.id,
                    data: String::new(),
                    path: String::new(),
                    width: 0,
                    height: 0,
                    origin_width: image.width,
                    origin_height: image.height,
                    format: image.format,
                    pending: false,
                    failed: true,
                    error,
                }
            }
        };
        let _ = app.emit("chat://image", payload);
    });
}

async fn download_image(
    app: &AppHandle,
    image: &sse::CreationImage,
) -> Result<(String, String, Option<(u32, u32)>), String> {
    use base64::Engine;

    super::util::install_crypto_provider();
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(60))
        .build()
        .map_err(|error| error.to_string())?;
    let response = client
        .get(&image.url)
        .header(reqwest::header::REFERER, "https://www.doubao.com/")
        .send()
        .await
        .map_err(|error| format!("下载失败：{error}"))?;
    if !response.status().is_success() {
        return Err(format!("下载返回 {}", response.status()));
    }
    let bytes = response.bytes().await.map_err(|error| error.to_string())?;
    if bytes.is_empty() {
        return Err("下载到 0 字节".into());
    }

    let root = app.state::<McpManager>().workspace();
    // 用 key 的尾段做文件名：同一张图不管下发几次，本地只有一份。
    let tail = image.file_key.rsplit('/').next().unwrap_or("image");
    let path = crate::tools::mcp::uploads::save(&root, &format!("doubao-{tail}"), &bytes)?;
    crate::tools::mcp::uploads::prune(&root, 50);

    let data = base64::engine::general_purpose::STANDARD.encode(&bytes);
    // 实际拿到的像素尺寸：`image_thumb.url` 指向的是缩略图模板，通常远小于服务端
    // 声明的原图尺寸（实测 288x384 vs 1344x1792），这里以真实字节为准。
    let actual = super::util::image_size(&bytes);
    Ok((path, data, actual))
}

/// 一轮读流需要的全部上下文。参数有九个，直接列出来调用点太难对，
/// 打包成结构体后每个值都有名字。
struct RoundCall<'a> {
    app: &'a AppHandle,
    chat: &'a mut Chat,
    prompt: &'a str,
    mode: Mode,
    attachments: &'a UploadBatch,
    stream_id: &'a str,
    round: usize,
    skill: Option<u16>,
    image_model: Option<&'a str>,
}

async fn stream_round(call: RoundCall<'_>) -> Result<Round, String> {
    let RoundCall {
        app,
        chat,
        prompt,
        mode,
        attachments,
        stream_id,
        round,
        skill,
        image_model,
    } = call;
    let mut filter = ToolFilter::new();
    let mut blocks: Vec<(String, String)> = Vec::new();
    let mut open: Option<(String, bool, usize)> = None;
    let mut seq = 0usize;

    // 技能请求的正文经常是服务端把用户原话原样回显一遍（音乐生成实测如此）。
    // 那不是回答，直接推给前端就成了「卡片下面重复一遍提示词」。
    // 所以先把文本攒起来，收尾时和 prompt 比对，完全一致就整段丢掉。
    let defer_text = skill.is_some();
    let mut deferred = String::new();

    let outcome: Outcome = {
        let mut on_delta = |chunk: &str| {
            for item in filter.push(chunk) {
                match item {
                    Chunk::Text(text) => {
                        if defer_text {
                            deferred.push_str(&text);
                        } else {
                            emit_delta(app, stream_id, &text);
                        }
                    }
                    Chunk::Opened => {
                        let id = format!("tp_{round}_{seq}");
                        seq += 1;
                        open = Some((id, false, 0));
                    }
                    Chunk::Progress(chars) => {
                        if let Some((id, created, reported)) = open.as_mut() {
                            let name = peek_tool_name(filter.buffered()).unwrap_or_default();
                            if !*created && !name.is_empty() {
                                *created = true;
                                *reported = chars;
                                emit_tool_pending(
                                    app,
                                    stream_id,
                                    id,
                                    &name,
                                    "正在接收工具参数…",
                                );
                            } else if *created && chars >= *reported + 200 {
                                *reported = chars;
                                emit_tool_pending(
                                    app,
                                    stream_id,
                                    id,
                                    &name,
                                    &format!("正在接收工具参数：{chars} 字…"),
                                );
                            }
                        }
                    }
                    Chunk::Block(block) => {
                        let id = open
                            .take()
                            .map(|(id, _, _)| id)
                            .unwrap_or_else(|| format!("tp_{round}_{seq}"));
                        blocks.push((id, block));
                    }
                }
            }
        };

        let reason_app = app.clone();
        let reason_id = stream_id.to_string();
        let mut on_reasoning = move |chunk: &str| {
            let _ = reason_app.emit(
                "chat://reasoning",
                ReasoningPayload {
                    stream_id: reason_id.clone(),
                    text: chunk.to_string(),
                },
            );
        };
        let check_app = app.clone();
        let check_id = stream_id.to_string();
        let should_continue = move || check_app.state::<ActiveStreams>().is_active(&check_id);

        let cite_app = app.clone();
        let cite_id = stream_id.to_string();
        let mut on_citations = move |list: &[sse::Citation]| {
            let _ = cite_app.emit(
                "chat://citations",
                CitationsPayload {
                    stream_id: cite_id.clone(),
                    sources: list.to_vec(),
                },
            );
        };

        // 图片：不再先推远端地址。界面只用本地渲染——下载完成后再一次性推 base64，
        // 失败则推一个带 failed 标记的占位。
        // pending 记录在途下载数，send_streaming 返回后要等它归零再收尾。
        let pending_images = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let image_app = app.clone();
        let image_id = stream_id.to_string();
        let pending_for_image = pending_images.clone();
        let mut on_image = move |image: &sse::CreationImage| {
            pending_for_image.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            spawn_image_download(
                image_app.clone(),
                image_id.clone(),
                image.clone(),
                pending_for_image.clone(),
            );
        };

        // 歌曲：字段一到就推一次，让前端先把卡片画出来。歌要写两分钟，
        // 全等下载完再显示会让用户以为卡住了。下载完会再推一次带本地路径的。
        let music_app = app.clone();
        let music_id = stream_id.to_string();
        let mut on_music = move |track: &sse::MusicTrack| {
            let _ = music_app.emit(
                "chat://music",
                MusicPayload {
                    stream_id: music_id.clone(),
                    video_id: track.video_id.clone(),
                    title: track.title.clone(),
                    lyric: track.lyric.clone(),
                    cover: track.cover.clone(),
                    path: String::new(),
                    abs_path: String::new(),
                    duration: track.duration,
                    failed: false,
                    error: String::new(),
                },
            );
        };

        let result = chat
            .send_streaming(
                prompt,
                mode,
                attachments,
                &should_continue,
                &mut on_delta,
                &mut on_reasoning,
                &mut on_citations,
                &mut on_image,
                &mut on_music,
                skill,
                image_model,
            )
            .await;

        // 等图片下载完再收尾。
        //
        // 不等的话 `chat://image-local` 会落在 `chat://done` 之后：前端此刻已经把这条消息
        // 定稿（stream.finished），事件会被丢掉，parts 里就只剩一个远端 URL ——
        // 既没有本地路径，也没有离线可用的 base64。最多等 8 秒，失败也不阻塞。
        if pending_images.load(std::sync::atomic::Ordering::SeqCst) > 0 {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(8);
            while std::time::Instant::now() < deadline {
                if pending_images.load(std::sync::atomic::Ordering::SeqCst) == 0 {
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_millis(120)).await;
            }
        }

        match result {
            Ok(outcome) => outcome,
            Err(error) => {
                // 风控/限流：结构化状态必须先推给前端（画阻断卡片），
                // 再按原来的错误路径收尾。压成一句"接口可能已变更"等于把人带偏。
                if let Some(risk) = chat.last_risk.take() {
                    risk::record(app, stream_id, risk);
                }
                return Err(error);
            }
        }
    };

    for item in filter.finish() {
        match item {
            Chunk::Text(text) => {
                if defer_text {
                    deferred.push_str(&text);
                } else {
                    emit_delta(app, stream_id, &text);
                }
            }
            Chunk::Block(block) => {
                let id = open
                    .take()
                    .map(|(id, _, _)| id)
                    .unwrap_or_else(|| format!("tp_{round}_{seq}"));
                blocks.push((id, block));
            }
            _ => {}
        }
    }

    // 技能请求缓冲下来的正文：和 prompt 一样就是服务端回显了用户原话，丢掉；
    // 不一样说明模型确实说了点什么，补推给前端。
    if defer_text && !deferred.trim().is_empty() && deferred.trim() != prompt.trim() {
        emit_delta(app, stream_id, &deferred);
    }

    // 歌曲：一次生成一首，等下载落盘再推事件，避免被 chat://done 抢先。
    // 只处理拿到下载地址的那些——没有 url 说明还在生成。
    for track in &outcome.music {
        if track.url.is_empty() {
            continue;
        }
        download_and_emit_music(app, stream_id, track).await;
    }

    let _ = outcome.answer_finished;
    Ok(Round {
        blocks,
        interrupted: outcome.interrupted,
    })
}

/// 一轮读流的结果：收到的工具块，以及这轮是不是被用户叫停的。
struct Round {
    blocks: Vec<(String, String)>,
    interrupted: bool,
}

async fn execute_tool(app: &AppHandle, stream_id: &str, intent: &Intent) -> (String, Option<String>) {
    let args_text = intent.args_text();
    let granted = permissions::ensure_allowed_or_cancelled(
        app,
        &intent.name,
        &intent.server,
        &args_text,
        &|| is_active(app, stream_id),
    )
    .await;
    match granted {
        Ok(()) => {
            // 传 sink：read_media_files / render_pdf_pages 不直接返回图片，
            // 而是把路径塞进队列，由下一轮 take_queued_media 上传成 attachment。
            let media = crate::agent::media::StreamMedia::new(app.clone(), stream_id.to_string());
            let result = app
                .state::<McpManager>()
                .call_with_media(
                    app,
                    &intent.server,
                    &intent.name,
                    intent.args.clone(),
                    Some(&media),
                )
                .await;
            match result {
                Ok(text) => (text, None),
                Err(message) => (format!("工具执行失败：{message}"), Some(message)),
            }
        }
        Err(message) => (
            format!("工具执行失败（未获授权）：{message}"),
            Some(message),
        ),
    }
}

/// 把上一轮工具加载的图片读出来上传，供本轮作为附件发出。
///
/// 这是 `MediaSink` 在豆包链路的消费端：OpenAI 把队列读成 `image_url`，
/// 豆包没有多模态入参，只能走 attachment uri。
async fn take_queued_media(
    app: &AppHandle,
    stream_id: &str,
    chat: &mut Chat,
) -> Result<Option<UploadBatch>, String> {
    let paths = app
        .state::<crate::agent::media::QueuedImages>()
        .take(stream_id);
    if paths.is_empty() {
        return Ok(None);
    }

    let root = app.state::<McpManager>().workspace();
    let mut attachments: Vec<Attachment> = Vec::new();
    for path in paths {
        let Ok(target) = crate::tools::mcp::files::resolve(&root, &path) else {
            continue;
        };
        let Ok(bytes) = std::fs::read(&target) else {
            continue;
        };
        if bytes.is_empty() {
            continue;
        }
        let name = target
            .file_name()
            .map(|value| value.to_string_lossy().to_string())
            .unwrap_or_else(|| "image.png".to_string());
        attachments.push(Attachment { name, bytes });
    }

    if attachments.is_empty() {
        return Ok(None);
    }
    chat.upload(&attachments).await.map(Some)
}

struct BlockOutcome {
    results: Vec<(String, String)>,
    parse_errors: Vec<String>,
    executed: usize,
    /// 这一轮里失败的调用数（被拒 + 执行报错），用来给模型报"累计第几次出错"。
    failed: usize,

    // 执行途中被停止。此时 results 只含已完成的调用，不能再拿去回灌或继续下一轮。
    cancelled: bool,
}

/// 一条工具结果算不算失败。文案由 `execute_tool` 和本模块的拒绝分支固定产出。
fn is_failure(output: &str) -> bool {
    output.starts_with("工具执行失败")
        || output.starts_with("这个工具在当前链路不可用")
        || output.contains("与之前完全相同")
}

/// 把这一轮收到的工具块按顺序执行。
///
/// `run` 由调用方提供（它会发事件、走审批、调工具），这里只管顺序、去重和取消：
/// 每个工具开跑前都问一次 `active`，所以"点了停止"最多再执行完当前这一个。
async fn run_blocks<F, Fut>(
    blocks: &[(String, String)],
    available: &[(String, String)],
    active: &(dyn Fn() -> bool + Sync),
    mut run: F,
) -> BlockOutcome
where
    F: FnMut(String, Intent) -> Fut,
    Fut: std::future::Future<Output = String>,
{
    let mut outcome = BlockOutcome {
        results: Vec::new(),
        parse_errors: Vec::new(),
        executed: 0,
        failed: 0,
        cancelled: false,
    };

    for (call_id, block) in blocks {
        if !active() {
            outcome.cancelled = true;
            return outcome;
        }

        let intent = match tools::parse(block) {
            Ok(intent) => intent,
            Err(error) => {
                outcome.parse_errors.push(error);
                continue;
            }
        };

        // 内置工具（shell）按白名单放行；外部 MCP 工具以「当前实际提供的工具」为准，
        // 这样豆包和 OpenAI 链路能用同一批工具。
        let allowed = (intent.server == tools::SERVER
            && tools::EXPOSED.contains(&intent.name.as_str()))
            || available
                .iter()
                .any(|(server, name)| server == &intent.server && name == &intent.name);

        if !allowed {
            outcome.failed += 1;
            outcome.results.push((
                format!("{}__{}", intent.server, intent.name),
                format!(
                    "这个工具在当前链路不可用：{}。内置可用的是 {}；外部 MCP 工具以 list_tools 的结果为准。",
                    intent.name,
                    tools::EXPOSED.join(" / ")
                ),
            ));
            continue;
        }

        // 不判重：同样的调用允许重试。模型看不到自己的历史轮次，
        // 拦下来只会让它卡住；真要失控，靠"连续空转"和用户手动停兜底。
        let output = run(call_id.clone(), intent.clone()).await;
        if is_failure(&output) {
            outcome.failed += 1;
        }
        outcome.results.push((intent.name.clone(), output));
        outcome.executed += 1;
    }

    outcome
}

/// 从还没收完的工具块里先看出工具名，好让卡片尽早在界面上出现。
fn peek_tool_name(buffer: &str) -> Option<String> {
    let start = buffer.find("\"name\"")? + "\"name\"".len();
    let rest = &buffer[start..];
    let colon = rest.find(':')?;
    let after = rest[colon + 1..].trim_start();
    let quote = after.find('"')?;
    let tail = &after[quote + 1..];
    let end = tail.find('"')?;
    let name = &tail[..end];
    if name.is_empty() {
        None
    } else {
        Some(name.to_string())
    }
}

/// 工具参数还在流式接收时，先建一张卡片并显示进度。
fn emit_tool_pending(app: &AppHandle, stream_id: &str, id: &str, name: &str, note: &str) {
    let _ = app.emit(
        "chat://tool-call",
        ToolCallPayload {
            stream_id: stream_id.to_string(),
            id: id.to_string(),
            name: name.to_string(),
            server: tools::SERVER.to_string(),
            arguments: String::new(),
            phase: "preparing".into(),
            result: Some(note.to_string()),
            error: None,
        },
    );
}

fn emit_delta(app: &AppHandle, stream_id: &str, text: &str) {
    if text.is_empty() {
        return;
    }
    let _ = app.emit(
        "chat://delta",
        DeltaPayload {
            stream_id: stream_id.to_string(),
            text: text.to_string(),
        },
    );
}

#[allow(clippy::too_many_arguments)]
fn emit_tool(
    app: &AppHandle,
    stream_id: &str,
    id: &str,
    intent: &Intent,
    phase: &str,
    result: Option<String>,
    error: Option<String>,
) {
    let _ = app.emit(
        "chat://tool-call",
        ToolCallPayload {
            stream_id: stream_id.to_string(),
            id: id.to_string(),
            name: intent.name.clone(),
            server: tools::SERVER.to_string(),
            arguments: intent.args_text(),
            phase: phase.to_string(),
            result: result.map(|text| tools::truncate(&text, 4_000)),
            error,
        },
    );
}

fn is_active(app: &AppHandle, stream_id: &str) -> bool {
    app.state::<ActiveStreams>().is_active(stream_id)
}

fn mode_of(app: &AppHandle) -> Mode {
    Mode::parse(&models::doubao_config(app).mode).unwrap_or(Mode::Fast)
}

fn last_user_message(
    app: &AppHandle,
    conversation_id: &str,
) -> Result<(String, String, serde_json::Value), String> {
    let stored = app.state::<Storage>().messages(conversation_id)?;
    let Some(message) = stored.iter().rev().find(|item| item.role == "user") else {
        return Err("会话里没有用户消息".into());
    };
    Ok((
        message.id.clone(),
        user_text_of(message)?,
        message.parts.clone(),
    ))
}

fn user_text_of(message: &StoredMessage) -> Result<String, String> {
    let text = projection::message_text(&message.parts);
    // 只有附件、没有文字也算合法输入；两样都没有才拒绝。
    if text.trim().is_empty() && count_attachments(&message.parts) == 0 {
        return Err("这条消息没有可以发给豆包的内容".into());
    }
    Ok(text)
}

/// 单份附件的上限。豆包自己没给明确限制，这里只是防止把几百 MB 的东西读进内存。
const MAX_ATTACHMENT_BYTES: u64 = 32 * 1024 * 1024;

/// 从消息 parts 里凑出可以上传的附件（带字节）。
///
/// 图片取 parts 里的 base64；文件读磁盘（`path` 相对工作目录）；文件夹跳过
/// （豆包不能上传目录，由调用方在正文里说明）。
fn collect_attachments(app: &AppHandle, parts: &serde_json::Value) -> Vec<Attachment> {
    use base64::Engine;

    let root = crate::app::paths::workspace(app);
    let mut out: Vec<Attachment> = Vec::new();
    let Some(items) = parts.as_array() else {
        return out;
    };

    for part in items {
        match part.get("type").and_then(|value| value.as_str()) {
            Some("image") => {
                let Some(data) = part.get("data").and_then(|value| value.as_str()) else {
                    continue;
                };
                let mime = part
                    .get("mime")
                    .and_then(|value| value.as_str())
                    .unwrap_or("image/png");
                // mime 的 subtype 基本就是扩展名，唯独 jpeg 要写成 jpg。
                let extension = match mime.rsplit('/').next().unwrap_or("") {
                    "jpeg" => "jpg",
                    "" => "png",
                    other => other,
                };
                let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(data) else {
                    continue;
                };
                if bytes.is_empty() || bytes.len() as u64 > MAX_ATTACHMENT_BYTES {
                    continue;
                }
                let name = part
                    .get("name")
                    .and_then(|value| value.as_str())
                    .map(str::to_string)
                    .unwrap_or_else(|| format!("image-{}.{extension}", out.len() + 1));
                out.push(Attachment { name, bytes });
            }
            Some("file") => {
                if part.get("tooLarge").and_then(|value| value.as_bool()) == Some(true) {
                    continue;
                }
                let Some(path) = part.get("path").and_then(|value| value.as_str()) else {
                    continue;
                };
                let Ok(target) = crate::tools::mcp::files::resolve(&root, path) else {
                    continue;
                };
                if !target.is_file() {
                    continue;
                }
                if let Ok(meta) = std::fs::metadata(&target) {
                    if meta.len() > MAX_ATTACHMENT_BYTES {
                        continue;
                    }
                }
                let Ok(bytes) = std::fs::read(&target) else {
                    continue;
                };
                if bytes.is_empty() {
                    continue;
                }
                let name = part
                    .get("name")
                    .and_then(|value| value.as_str())
                    .map(str::to_string)
                    .or_else(|| {
                        target
                            .file_name()
                            .map(|name| name.to_string_lossy().to_string())
                    })
                    .unwrap_or_else(|| "attachment".to_string());
                out.push(Attachment { name, bytes });
            }
            _ => {}
        }
    }

    out
}

// 补课范围：远端最后看到的那条之后；紧跟的助手回复是它自己说的，要跳过。
/// 远端接下来还该补哪些本地消息。和 `format_catch_up` 用同一条规则。
fn unread_messages<'a>(
    stored: &'a [StoredMessage],
    synced_id: Option<&str>,
) -> Vec<&'a StoredMessage> {
    let position = synced_id.and_then(|id| stored.iter().position(|item| item.id == id));
    let (start, drop_own_reply) = match position {
        Some(index) => ((index + 1).min(stored.len()), true),
        None => (0, false),
    };

    let mut items: Vec<&StoredMessage> = stored[start..].iter().collect();
    if drop_own_reply && items.first().map(|item| item.role.as_str()) == Some("assistant") {
        items.remove(0);
    }
    items
}

fn format_catch_up(items: &[&StoredMessage]) -> Option<String> {
    let mut lines: Vec<(String, String)> = Vec::new();
    for item in items {
        // 用 user_content：正文 + 附件说明（含路径）。只用 message_text 会把附件整个丢掉，
        // 导致从 OpenAI 切回豆包时，豆包不知道历史里有过什么文件。
        let text = if item.role == "user" {
            projection::user_content(&item.parts)
        } else {
            projection::message_text(&item.parts)
        };
        let text = text.trim();
        if text.is_empty() {
            continue;
        }
        lines.push((
            item.role.clone(),
            tools::truncate(text, MAX_CATCH_UP_MESSAGE_CHARS),
        ));
    }
    if lines.is_empty() {
        return None;
    }

    let total = lines.len();
    let mut kept: Vec<(String, String)> = Vec::new();
    let mut chars = 0usize;
    for (role, text) in lines.into_iter().rev() {
        chars += text.chars().count();
        if !kept.is_empty() && (kept.len() >= MAX_CATCH_UP_MESSAGES || chars > MAX_CATCH_UP_CHARS) {
            break;
        }
        kept.push((role, text));
    }
    let omitted = kept.len() < total;
    kept.reverse();

    let mut block = String::from("【这段时间你和用户的对话你没参与，先同步给你】");
    if omitted {
        block.push_str("\n（更早的内容已省略）");
    }
    for (role, text) in &kept {
        let who = if role == "assistant" { "你" } else { "用户" };
        block.push_str(&format!("\n\n{who}：{text}"));
    }
    block.push_str("\n\n（以上是补给你的历史。下面是用户现在的新消息，请结合上面的内容回答。）");
    Some(block)
}

fn catch_up_block(
    app: &AppHandle,
    conversation_id: &str,
    current_id: &str,
    synced_id: Option<&str>,
) -> Result<Option<String>, String> {
    let stored = app.state::<Storage>().messages(conversation_id)?;
    // 当前这条用户消息紧接着会单独发出去，所以不放进补课包。
    let items: Vec<&StoredMessage> = unread_messages(&stored, synced_id)
        .into_iter()
        .filter(|item| item.id != current_id)
        .collect();
    Ok(format_catch_up(&items))
}

/// 切换前给用户看的预估：切到豆包会补发多少。
#[derive(Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CatchUpPreview {
    pub messages: usize,
    pub chars: usize,
    pub omitted: bool,
    pub fresh: bool,
}

/// 下一步实际会补发什么：和 `format_catch_up` 用同一条规则，
/// 否则用户看到的数字和真正发出去的内容会对不上。
fn preview_stats(stored: &[StoredMessage], synced_id: Option<&str>, fresh: bool) -> CatchUpPreview {
    // 这里不剔除当前消息：预览统计"从现在起的全部",而计算发生在发送之前。
    let items = unread_messages(stored, synced_id);
    let texts: Vec<String> = items
        .iter()
        .map(|item| {
            // 和 format_catch_up 用同一份投影，否则预览字数与实际补发内容对不上。
            let text = if item.role == "user" {
                projection::user_content(&item.parts)
            } else {
                projection::message_text(&item.parts)
            };
            text.trim().to_string()
        })
        .filter(|text| !text.is_empty())
        .collect();
    let total = texts.len();

    let mut kept = 0usize;
    let mut chars = 0usize;
    for text in texts.iter().rev() {
        let len = text.chars().count().min(MAX_CATCH_UP_MESSAGE_CHARS);
        if kept > 0 && (kept >= MAX_CATCH_UP_MESSAGES || chars + len > MAX_CATCH_UP_CHARS) {
            break;
        }
        kept += 1;
        chars += len;
    }

    CatchUpPreview {
        messages: kept,
        chars,
        omitted: kept < total,
        fresh,
    }
}

#[tauri::command]
pub fn doubao_catch_up_preview(
    app: AppHandle,
    conversation_id: Option<String>,
) -> Result<CatchUpPreview, String> {
    let Some(id) = conversation_id else {
        return Ok(CatchUpPreview {
            messages: 0,
            chars: 0,
            omitted: false,
            fresh: true,
        });
    };
    let storage = app.state::<Storage>();
    let stored = storage.messages(&id)?;
    // 只要远端会话曾经建立过，就不是"全新"——哪怕当前流被停止、
    // 所以还停在"远端已看到上一条"的状态，用户看到的也该是"还差多少"。
    let session = storage
        .remote_session(&id)?
        .filter(|session| session.provider == PROVIDER);
    let fresh = session
        .as_ref()
        .map(|item| item.remote_id.is_empty())
        .unwrap_or(true);
    let synced = session.and_then(|item| item.synced_message_id);
    Ok(preview_stats(&stored, synced.as_deref(), fresh))
}

fn count_attachments(parts: &serde_json::Value) -> usize {
    parts
        .as_array()
        .map(|items| {
            items
                .iter()
                .filter(|part| {
                    matches!(
                        part.get("type").and_then(|value| value.as_str()),
                        Some("file") | Some("folder") | Some("image")
                    )
                })
                .count()
        })
        .unwrap_or(0)
}

/// 给模型的附件说明，**只覆盖没能随消息发出去的那部分**。
///
/// 上传成功的附件已经在 `attachment_block` 里，不需要再用文字介绍——重复介绍会让模型
/// 以为有两份。这里只说明被跳过的（文件夹、过大、读不到），避免模型凭空编内容。
fn attachment_note(parts: &serde_json::Value, uploaded: &UploadBatch) -> String {
    let total = count_attachments(parts);
    let sent = uploaded.items.len();
    if sent >= total {
        return String::new();
    }
    format!(
        "（这条消息里还有 {} 个附件没能随消息发出去：豆包只能接收单个文件，\
         文件夹、过大的文件和读不到的文件都发不了。如果用户问起，请让他换成单个文件，\
         或者直接把关键内容贴成文字。）",
        total - sent
    )
}

fn restore_session(
    app: &AppHandle,
    conversation_id: &str,
    chat: &mut Chat,
) -> Result<Option<String>, String> {
    let Some(saved) = app.state::<Storage>().remote_session(conversation_id)? else {
        return Ok(None);
    };
    if saved.provider != PROVIDER || saved.remote_id.is_empty() {
        return Ok(None);
    }
    chat.set_session(Session {
        conversation_id: saved.remote_id,
        section_id: saved.section_id,
        last_index: saved.last_index,
        tools_introduced: saved.tools_introduced,
    });
    Ok(saved.synced_message_id)
}

fn save_session(
    app: &AppHandle,
    conversation_id: &str,
    session: &Session,
    synced_message_id: &str,
) -> Result<(), String> {
    if session.conversation_id.is_empty() {
        return Ok(());
    }
    app.state::<Storage>().save_remote_session(&RemoteSession {
        conversation_id: conversation_id.to_string(),
        provider: PROVIDER.to_string(),
        remote_id: session.conversation_id.clone(),
        section_id: session.section_id.clone(),
        last_index: session.last_index,
        synced_message_id: Some(synced_message_id.to_string()),
        tools_introduced: session.tools_introduced,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn msg(id: &str, role: &str, text: &str) -> StoredMessage {
        StoredMessage {
            id: id.into(),
            conversation_id: "c".into(),
            role: role.into(),
            parts: serde_json::json!([{"type": "text", "text": text}]),
            created_at: 1,
        }
    }

    #[test]
    fn catch_up_skips_what_the_remote_already_said() {
        let stored = vec![
            msg("u1", "user", "一"),
            msg("a1", "assistant", "一回复"),
            msg("u2", "user", "二"),
            msg("a2", "assistant", "二回复"),
            msg("u3", "user", "三"),
        ];
        let items = unread_messages(&stored, Some("u1"));
        let ids: Vec<&str> = items.iter().map(|item| item.id.as_str()).collect();
        assert_eq!(ids, vec!["u2", "a2", "u3"], "自己的回复要被跳过");

        // 当前消息由 catch_up_block 这一步剔除，不进补课包
        let sent: Vec<&StoredMessage> = items.into_iter().filter(|item| item.id != "u3").collect();
        let block = format_catch_up(&sent).unwrap();
        assert!(block.starts_with("【这段时间你和用户的对话你没参与"));
        assert!(block.contains("用户：二"));
        assert!(block.contains("你：二回复"));
        assert!(!block.contains("一回复"), "不该把豆包自己说过的话再发回去");
        assert!(block.contains("下面是用户现在的新消息"));
    }

    #[test]
    fn preview_counts_what_would_be_sent() {
        let stored = vec![
            msg("u1", "user", "一"),
            msg("a1", "assistant", "一回复"),
            msg("u2", "user", "二"),
            msg("a2", "assistant", "二回复"),
        ];

        let fresh = preview_stats(&stored, None, true);
        assert_eq!(fresh.messages, 4);
        assert!(fresh.fresh);
        assert!(!fresh.omitted);
        assert_eq!(fresh.chars, 1 + 3 + 1 + 3);

        let after_u1 = preview_stats(&stored, Some("u1"), false);
        assert_eq!(after_u1.messages, 2);
        assert!(!after_u1.fresh);

        let caught_up = preview_stats(&stored, Some("a2"), false);
        assert_eq!(caught_up.messages, 0);
        assert_eq!(caught_up.chars, 0);
    }

    #[test]
    fn preview_reports_truncation() {
        let count = MAX_CATCH_UP_MESSAGES + 20;
        let stored: Vec<StoredMessage> = (0..count)
            .map(|index| {
                let role = if index % 2 == 0 { "user" } else { "assistant" };
                msg(&format!("m{index}"), role, &format!("第{index}条"))
            })
            .collect();
        let preview = preview_stats(&stored, None, true);
        assert_eq!(preview.messages, MAX_CATCH_UP_MESSAGES);
        assert!(preview.omitted);
    }

    /// 远端会话已经建立过（哪怕当前游标还停在用户消息上），就不该再报 fresh。
    #[test]
    fn established_remote_is_not_reported_as_fresh() {
        let stored = vec![msg("u1", "user", "一"), msg("a1", "assistant", "半截回复")];

        let established = preview_stats(&stored, Some("u1"), false);
        assert!(!established.fresh, "远端建立过就不再是全新会话");
        assert_eq!(
            established.messages, 0,
            "紧跟游标的那条回复是远端自己生成的（哪怕被停止截断），不该回灌给它"
        );

        let brand_new = preview_stats(&stored, None, true);
        assert!(brand_new.fresh);
        assert_eq!(brand_new.messages, 2);
    }

    #[test]
    fn nothing_to_catch_up_when_nothing_happened_meanwhile() {
        let stored = vec![
            msg("u1", "user", "一"),
            msg("a1", "assistant", "一回复"),
            msg("u2", "user", "二"),
        ];
        let ids: Vec<&str> = unread_messages(&stored, Some("u1"))
            .iter()
            .map(|item| item.id.as_str())
            .collect();
        assert_eq!(ids, vec!["u2"], "紧跟游标的助手回复是远端自己说的，要跳过；只补用户的新话");
    }

    #[test]
    fn fresh_remote_takes_everything_before_current() {
        let stored = vec![
            msg("u1", "user", "一"),
            msg("a1", "assistant", "一回复"),
            msg("u2", "user", "二"),
        ];
        let items = unread_messages(&stored, None);
        let ids: Vec<&str> = items.iter().map(|item| item.id.as_str()).collect();
        assert_eq!(ids, vec!["u1", "a1", "u2"], "没有游标时从最早一条开始");
    }

    #[test]
    fn catch_up_keeps_only_the_most_recent_messages() {
        let count = MAX_CATCH_UP_MESSAGES + 20;
        let stored: Vec<StoredMessage> = (0..count)
            .map(|index| {
                let role = if index % 2 == 0 { "user" } else { "assistant" };
                msg(&format!("m{index}"), role, &format!("第{index}条"))
            })
            .collect();
        let items: Vec<&StoredMessage> = stored.iter().collect();
        let block = format_catch_up(&items).unwrap();
        assert!(block.contains("更早的内容已省略"));
        assert!(block.contains(&format!("第{}条", count - 1)), "最近的必须在");
        assert!(!block.contains("第0条"), "最早的该被丢掉");
    }

    #[test]
    fn a_long_conversation_is_carried_over_whole() {
        // 200 条以内的对话应该原样带过去，不能被截
        let stored: Vec<StoredMessage> = (0..120)
            .map(|index| {
                let role = if index % 2 == 0 { "user" } else { "assistant" };
                msg(&format!("m{index}"), role, "短消息")
            })
            .collect();
        let items: Vec<&StoredMessage> = stored.iter().collect();
        let block = format_catch_up(&items).unwrap();
        assert!(!block.contains("更早的内容已省略"));
        assert!(block.contains("第0条") || block.contains("用户：短消息"));
    }

    #[test]
    fn catch_up_ignores_empty_messages_and_returns_none() {
        let stored = [
            StoredMessage {
                id: "u1".into(),
                conversation_id: "c".into(),
                role: "user".into(),
                parts: serde_json::json!([{"type": "tool", "name": "read_file"}]),
                created_at: 1,
            },
            msg("u2", "user", "  "),
        ];
        let items: Vec<&StoredMessage> = stored.iter().collect();
        assert!(format_catch_up(&items).is_none());
    }

    /// 补课块要带上附件路径，否则从 OpenAI 切回豆包时它会以为历史里没有文件。
    #[test]
    fn catch_up_includes_attachment_paths() {
        let stored = [StoredMessage {
            id: "u1".into(),
            conversation_id: "c".into(),
            role: "user".into(),
            parts: serde_json::json!([
                {"type": "text", "text": "帮我看看这个"},
                {"type": "file", "name": "推免材料.pdf", "path": "uploads/abc.pdf", "size": 1024}
            ]),
            created_at: 1,
        }];
        let items: Vec<&StoredMessage> = stored.iter().collect();
        let block = format_catch_up(&items).expect("应有补课内容");
        assert!(block.contains("推免材料.pdf"), "{block}");
        assert!(block.contains("uploads/abc.pdf"), "必须带上路径：{block}");
        assert!(block.contains("read_document"), "要指明用哪个工具读：{block}");
    }

    #[test]
    fn user_text_keeps_only_the_body() {
        // 附件说明已交给 attachment_note（它要按上传结果算），正文不再夹带降级文案。
        let message = StoredMessage {
            id: "u".into(),
            conversation_id: "c".into(),
            role: "user".into(),
            parts: serde_json::json!([
                {"type": "text", "text": "看下这个"},
                {"type": "file", "name": "a.pdf"}
            ]),
            created_at: 1,
        };
        assert_eq!(user_text_of(&message).unwrap(), "看下这个");
    }

    #[test]
    fn attachment_only_message_is_accepted() {
        // 只发附件、不打字也算合法输入——正文留空，由 run() 补一句占位。
        let message = StoredMessage {
            id: "u".into(),
            conversation_id: "c".into(),
            role: "user".into(),
            parts: serde_json::json!([{"type": "file", "name": "a.pdf", "path": "uploads/a.pdf"}]),
            created_at: 1,
        };
        assert_eq!(user_text_of(&message).unwrap(), "");
    }

    #[test]
    fn empty_message_is_rejected() {
        let message = StoredMessage {
            id: "u".into(),
            conversation_id: "c".into(),
            role: "user".into(),
            parts: serde_json::json!([{"type": "tool", "name": "read_file"}]),
            created_at: 1,
        };
        assert!(user_text_of(&message).is_err());
    }

    fn uploaded_doc(name: &str) -> super::super::upload::Uploaded {
        super::super::upload::Uploaded {
            kind: super::super::upload::Kind::Document,
            name: name.into(),
            identifier: format!("id-{name}"),
            store_uri: format!("tos-cn-i-ik7evvg4ik/{name}"),
            size: 10,
            image: None,
        }
    }

    /// 全部上传成功时不要再啰嗦：附件已经在 attachment_block 里了，多说一句会让模型以为有两份。
    #[test]
    fn attachment_note_is_silent_when_everything_uploaded() {
        let parts = serde_json::json!([
            {"type": "text", "text": "看下"},
            {"type": "file", "name": "a.pdf", "path": "uploads/a.pdf"}
        ]);
        let batch = UploadBatch {
            local_message_id: "m".into(),
            items: vec![uploaded_doc("a.pdf")],
        };
        assert_eq!(attachment_note(&parts, &batch), "");
    }

    /// 文件夹这种发不出去的，要如实说明，别让模型编内容。
    #[test]
    fn attachment_note_reports_what_could_not_be_sent() {
        let parts = serde_json::json!([
            {"type": "text", "text": "看下"},
            {"type": "file", "name": "a.pdf", "path": "uploads/a.pdf"},
            {"type": "folder", "name": "proj"}
        ]);
        let batch = UploadBatch {
            local_message_id: "m".into(),
            items: vec![uploaded_doc("a.pdf")],
        };
        let note = attachment_note(&parts, &batch);
        assert!(note.contains("还有 1 个附件"), "实际：{note}");
        assert!(note.contains("文件夹"));
    }

    #[test]
    fn capability_note_keeps_native_abilities_alive() {
        assert!(CAPABILITY_NOTE.contains("联网搜索"));
        assert!(CAPABILITY_NOTE.contains("[标题](https://"));
        assert!(!CAPABILITY_NOTE.contains("不要用你自己的联网"));
    }

    #[test]
    fn peeks_tool_name_before_the_block_closes() {
        assert_eq!(
            peek_tool_name(r#"{"name":"write_file","args":{"path":"a""#),
            Some("write_file".into())
        );
        assert_eq!(
            peek_tool_name("{\n  \"args\": {},\n  \"name\" : \"read_file\"\n"),
            Some("read_file".into())
        );
        assert_eq!(peek_tool_name(r#"{"na"#), None);
        assert_eq!(peek_tool_name(r#"{"name":"#), None);
        assert_eq!(peek_tool_name(r#"{"name":"""#), None);
        assert_eq!(peek_tool_name(""), None);
    }

    #[test]
    fn counts_only_attachment_parts() {
        let parts = serde_json::json!([
            {"type": "text", "text": "看下这个"},
            {"type": "image", "mime": "image/png", "data": "x"},
            {"type": "file", "name": "a.pdf", "path": "uploads/a.pdf"},
            {"type": "folder", "name": "proj"},
            {"type": "tool", "name": "read_file"}
        ]);
        assert_eq!(count_attachments(&parts), 3);
        assert_eq!(count_attachments(&serde_json::json!([])), 0);
        assert_eq!(count_attachments(&serde_json::json!({})), 0);
    }

    fn tool_block(name: &str) -> (String, String) {
        (
            format!("id-{name}"),
            format!("{{\"name\":\"{name}\",\"args\":{{\"path\":\"a.txt\"}}}}"),
        )
    }

    /// 用户点了停止之后，已经收到但还没开跑的工具一个都不许执行。
    #[test]
    fn cancellation_before_execution_runs_nothing() {
        let blocks = vec![tool_block("write_file")];
        let mut ran = 0usize;

        let outcome = tauri::async_runtime::block_on(run_blocks(
            &blocks,
            &[],
            &|| false,
            |_id, _intent| {
                ran += 1;
                async { "不该被调用".to_string() }
            },
        ));

        assert!(outcome.cancelled);
        assert_eq!(outcome.executed, 0);
        assert_eq!(ran, 0, "停止之后不能再执行任何工具");
        assert!(outcome.results.is_empty());
    }

    /// 停止发生在两个块之间：第一个跑完，第二个不再跑。
    #[test]
    fn cancellation_between_blocks_stops_the_rest() {
        let blocks = vec![tool_block("read_file"), tool_block("write_file")];
        let mut ran: Vec<String> = Vec::new();
        let started = std::sync::atomic::AtomicUsize::new(0);

        let outcome = tauri::async_runtime::block_on(run_blocks(
            &blocks,
            &[],
            &|| started.load(std::sync::atomic::Ordering::SeqCst) == 0,
            |_id, intent| {
                started.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                ran.push(intent.name.clone());
                async move { "结果".to_string() }
            },
        ));

        assert!(outcome.cancelled);
        assert_eq!(ran, vec!["read_file"], "第二个工具应该被停止拦住");
        assert_eq!(outcome.executed, 1);
    }

    #[test]
    fn without_cancellation_every_exposed_tool_runs_in_order() {
        let blocks = vec![tool_block("read_file"), tool_block("list_dir")];
        let mut ran: Vec<String> = Vec::new();

        let outcome = tauri::async_runtime::block_on(run_blocks(
            &blocks,
            &[],
            &|| true,
            |_id, intent| {
                let name = intent.name.clone();
                ran.push(name.clone());
                async move { format!("{name} 的结果") }
            },
        ));

        assert!(!outcome.cancelled);
        assert_eq!(outcome.executed, 2);
        assert_eq!(ran, vec!["read_file", "list_dir"]);
        assert_eq!(outcome.results.len(), 2);
    }

    /// 重复调用现在也会执行（不判重，允许模型重试）；
    /// 只有不在白名单里的工具会被拒，并且算一次失败。
    #[test]
    fn duplicate_calls_run_but_unknown_tools_are_rejected() {
        let duplicate = tool_block("read_file");
        let blocks = vec![
            duplicate.clone(),
            duplicate,
            // 外部 MCP 工具名（server__tool）永远不在白名单里，用它验证"未暴露工具被拒"。
            (
                "id-x".into(),
                r#"{"name":"memory__search_nodes","args":{}}"#.to_string(),
            ),
        ];
        let mut ran = 0usize;

        let outcome = tauri::async_runtime::block_on(run_blocks(
            &blocks,
            &[],
            &|| true,
            |_id, _intent| {
                ran += 1;
                async { "ok".to_string() }
            },
        ));

        assert_eq!(ran, 2, "重复的调用也应该执行");
        assert_eq!(outcome.executed, 2);
        assert_eq!(outcome.failed, 1, "只有未暴露的那一个算失败");
        assert_eq!(outcome.results.len(), 3, "每个块都要有一条回灌结果");
    }

    /// 模型从 list_tools 抄来的 `shell__read_file` 应该被当成 `read_file` 执行，
    /// 不然它会一直撞「这个工具在当前链路不可用」。
    #[test]
    fn server_prefixed_tool_name_is_normalized() {
        let blocks = vec![(
            "id-1".into(),
            r#"{"name":"shell__read_file","args":{"path":"a.txt"}}"#.to_string(),
        )];
        let mut ran: Vec<String> = Vec::new();

        let outcome = tauri::async_runtime::block_on(run_blocks(
            &blocks,
            &[],
            &|| true,
            |_id, intent| {
                ran.push(intent.name.clone());
                async { "ok".to_string() }
            },
        ));

        assert_eq!(ran, vec!["read_file".to_string()], "前缀应被去掉");
        assert_eq!(outcome.executed, 1);
        assert!(outcome.results[0].1 == "ok");
    }

    /// 外部 MCP 工具只要当前真的提供了，豆包就能调——与 OpenAI 链路一致。
    #[test]
    fn external_mcp_tool_is_routed_when_available() {
        let blocks = vec![(
            "id-1".into(),
            r#"{"name":"memory__search_nodes","args":{"query":"x"}}"#.to_string(),
        )];
        let available = vec![("memory".to_string(), "search_nodes".to_string())];
        let mut ran: Vec<String> = Vec::new();

        let outcome = tauri::async_runtime::block_on(run_blocks(
            &blocks,
            &available,
            &|| true,
            |_id, intent| {
                ran.push(format!("{}__{}", intent.server, intent.name));
                async { "ok".to_string() }
            },
        ));

        assert_eq!(ran, vec!["memory__search_nodes".to_string()]);
        assert_eq!(outcome.executed, 1);
        assert_eq!(outcome.failed, 0);
    }

    /// 外部服务里不存在的工具仍然要拒，不能因为带 `__` 就放行。
    #[test]
    fn unknown_external_tool_is_rejected() {
        let blocks = vec![(
            "id-1".into(),
            r#"{"name":"memory__delete_everything","args":{}}"#.to_string(),
        )];
        let available = vec![("memory".to_string(), "search_nodes".to_string())];

        let outcome = tauri::async_runtime::block_on(run_blocks(
            &blocks,
            &available,
            &|| true,
            |_id, _intent| async { "不该执行".to_string() },
        ));

        assert_eq!(outcome.executed, 0);
        assert_eq!(outcome.failed, 1);
        assert!(outcome.results[0].1.contains("不可用"));
    }

    #[test]
    fn malformed_block_is_reported_as_parse_error() {
        let blocks = vec![("id-bad".into(), "not json".to_string())];

        let outcome = tauri::async_runtime::block_on(run_blocks(
            &blocks,
            &[],
            &|| true,
            |_id, _intent| async { String::new() },
        ));

        assert!(!outcome.cancelled);
        assert_eq!(outcome.executed, 0);
        assert_eq!(outcome.parse_errors.len(), 1);
        assert!(outcome.results.is_empty());
    }

    #[test]
    #[ignore]
    fn doubao_live_tool_protocol() {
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
        let identity = Identity::load(&path).expect("登录态应能读取");
        let mut chat = Chat::open(identity).expect("客户端初始化失败");

        let prompt = format!(
            "{}\n\n请读一下项目根目录下的 README.md，然后告诉我第一行内容。",
            tools::manifest()
        );
        let first = tauri::async_runtime::block_on(chat.send(&prompt, Mode::Fast))
            .expect("第一轮失败");
        println!("--- 第一轮原文 ---\n{}", first.text);

        let mut filter = ToolFilter::new();
        let mut chunks = filter.push(&first.text);
        chunks.extend(filter.finish());
        let blocks: Vec<String> = chunks
            .into_iter()
            .filter_map(|chunk| match chunk {
                Chunk::Block(block) => Some(block),
                _ => None,
            })
            .collect();
        assert!(
            !blocks.is_empty(),
            "模型没有按约定输出工具块，原文：{}",
            first.text
        );

        let intent = tools::parse(&blocks[0]).expect("工具块应能解析");
        println!("--- 解析出调用 ---\n{} {}", intent.name, intent.args);
        assert!(
            tools::EXPOSED.contains(&intent.name.as_str()),
            "调用了未暴露的工具：{}",
            intent.name
        );

        let follow = tools::format_results(
            &[(intent.name.clone(), "1\t# NibChat".to_string())],
            1,
            0,
        );
        let second = tauri::async_runtime::block_on(chat.send(&follow, Mode::Fast))
            .expect("第二轮失败");
        println!("--- 第二轮原文 ---\n{}", second.text);

        let mut filter = ToolFilter::new();
        let mut again = filter.push(&second.text);
        again.extend(filter.finish());
        let more = again
            .into_iter()
            .filter(|chunk| matches!(chunk, Chunk::Block(_)))
            .count();
        assert_eq!(more, 0, "给了结果之后不该再要工具");
        assert!(!second.text.trim().is_empty());
    }
}
