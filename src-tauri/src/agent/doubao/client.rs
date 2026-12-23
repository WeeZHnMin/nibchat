use std::collections::BTreeMap;
use std::time::Duration;

use futures_util::StreamExt;
use serde::Serialize;
use tauri::AppHandle;

use super::body::{self, Mode, Turn, TurnIds};
use super::identity::Identity;
use super::mssdk;
use super::risk::{self, RiskEvent};
use super::sign::Abogus;
use super::sse;
use super::upload::{Attachment, UploadBatch};
use super::util::{now_ms, now_sec, quote};

pub const BASE: &str = "https://www.doubao.com";
pub const PATH: &str = "/chat/completion";

const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const IDLE_TIMEOUT: Duration = Duration::from_secs(120);
const TOTAL_TIMEOUT: Duration = Duration::from_secs(300);
const MS_TOKEN_MAX_AGE_MS: u64 = 10 * 60 * 1000;

#[derive(Clone, Debug, Default)]
pub struct Session {
    pub conversation_id: String,
    pub section_id: String,
    pub last_index: Option<i64>,

    /// 完整工具清单是否已经发过。技能请求不能带 manifest，所以不能用
    /// 「会话是不是新的」来判断——那条路会让技能首发之后永远发不出清单。
    pub tools_introduced: bool,
}

impl Session {
    pub fn is_new(&self) -> bool {
        self.conversation_id.is_empty()
    }

    #[allow(dead_code)]
    pub fn reset(&mut self) {
        *self = Session::default();
    }
}

pub struct Outcome {
    pub text: String,

    #[allow(dead_code)]
    pub reasoning: String,
    pub events: BTreeMap<String, usize>,
    pub unknown_events: BTreeMap<String, usize>,
    pub end_type: Option<i64>,

    pub answer_finished: bool,

    /// 这一轮生成 / 编辑出来的图片（`creation_block`）。
    ///
    /// 实时推送走的是 `send_streaming` 的 `on_image` 回调；这里留一份完整列表，
    /// 方便调用方（测试 / 将来可能出现的非流式路径）一次拿到全部结果。
    #[allow(dead_code)]
    pub images: Vec<sse::CreationImage>,

    /// 这一轮生成出来的歌曲（`lyrics_to_songs_music_block`）。
    #[allow(dead_code)]
    pub music: Vec<sse::MusicTrack>,

    /// 读流是被 `should_continue()` 叫停的（用户点了停止），不是服务端正常结束。
    /// 这种情况下正文为空是预期内的，不能当成"接口变更"。
    pub interrupted: bool,
}

#[derive(Default)]
struct Acc {
    text: String,
    reasoning: String,
    events: BTreeMap<String, usize>,
    unknown: BTreeMap<String, usize>,
    end_type: Option<i64>,
    answer_finished: bool,
    fallback: Option<String>,

    thinking_ids: Vec<String>,

    current_thinking: bool,

    citations: Vec<sse::Citation>,

    /// 生成出来的图片，按 key 去重（同一个 patch 会重复下发）。
    images: Vec<sse::CreationImage>,

    /// 生成出来的歌曲，按 video_id 去重。
    music: Vec<sse::MusicTrack>,

    risk: Option<RiskEvent>,
}

impl Acc {
    // 判据是 parent_id 而不是 block_type：思考正文也是 10000，只是挂在 10040 下面。
    fn is_thinking(&mut self, delta: &sse::BlockDelta) -> bool {
        if delta.block_type == sse::BLOCK_THINKING {
            if !delta.block_id.is_empty() && !self.thinking_ids.contains(&delta.block_id) {
                self.thinking_ids.push(delta.block_id.clone());
            }
            return true;
        }

        !delta.parent_id.is_empty() && self.thinking_ids.contains(&delta.parent_id)
    }

    fn push(&mut self, text: &str, out: &mut Vec<(bool, String)>) {
        if self.current_thinking {
            self.reasoning.push_str(text);
            out.push((true, text.to_string()));
        } else {
            self.text.push_str(text);
            out.push((false, text.to_string()));
        }
    }
}

pub struct Chat {
    identity: Identity,
    session: Session,
    abogus: Abogus,
    ms_token: String,
    token_refreshed_at: Option<u64>,
    http: reqwest::Client,
    last_delivery_seen: bool,

    /// 最近一次请求被判风控/限流的结果。
    /// 单独存一份是因为 `send_once` 出错时返回的是 `String`，
    /// 结构化状态得让调用方（turn 模块）能取到并推给前端。
    pub last_risk: Option<RiskEvent>,
}

impl Chat {
    pub fn open(identity: Identity) -> Result<Self, String> {
        if !identity.is_logged_in() {
            return Err("尚未登录豆包，请先在设置页登录".into());
        }
        let ua = identity.user_agent();
        if ua.is_empty() {
            return Err("登录态里缺少 User-Agent，请重新登录豆包".into());
        }
        let ms_token = identity.ms_token();
        if ms_token.is_empty() {
            return Err("登录态里缺少 msToken，请重新登录豆包".into());
        }
        super::util::install_crypto_provider();
        let http = reqwest::Client::builder()
            .connect_timeout(CONNECT_TIMEOUT)
            .build()
            .map_err(|error| format!("初始化 HTTP 客户端失败：{error}"))?;
        let abogus = Abogus::new(ua);
        let token_refreshed_at = identity.ms_token_refreshed_at();
        Ok(Self {
            identity,
            session: Session::default(),
            abogus,
            ms_token,
            token_refreshed_at,
            http,
            last_delivery_seen: false,
            last_risk: None,
        })
    }

    pub fn open_from_app(app: &AppHandle) -> Result<Self, String> {
        Self::open(Identity::load_from_app(app)?)
    }

    pub async fn ensure_fresh_token(&mut self) {
        if token_needs_refresh(self.token_refreshed_at, now_ms()) {
            self.refresh_token().await;
        }
    }

    pub(crate) fn identity(&self) -> &Identity {
        &self.identity
    }

    pub(crate) fn identity_mut(&mut self) -> &mut Identity {
        &mut self.identity
    }

    pub(crate) fn ms_token_value(&self) -> &str {
        &self.ms_token
    }

    pub(crate) fn http_client(&self) -> &reqwest::Client {
        &self.http
    }

    pub(crate) fn sign_query(&mut self, query: &str, body: &str) -> String {
        self.abogus.sign(query, body)
    }

    pub(crate) fn adopt_ms_token(&mut self, token: &str) {
        if token.is_empty() {
            return;
        }
        self.ms_token = token.to_string();
        self.token_refreshed_at = Some(now_ms());
        if let Err(error) = self.identity.save_ms_token(token) {
            eprintln!("[doubao] 保存服务端轮换的 msToken 失败：{error}");
        }
    }

    pub fn session(&self) -> &Session {
        &self.session
    }

    /// 拿到可变借用，用于标记「工具清单已发」这类一次性状态。
    pub fn session_mut(&mut self) -> &mut Session {
        &mut self.session
    }

    /// 上传附件，拿到可以放进 completion 的登记结果。
    ///
    /// 复用 `self.identity` / `self.ms_token` / `self.abogus` 是刻意的：`a_bogus` 覆盖
    /// query 串，上传与对话必须同源，否则两套签名里必然有一套被服务端拒掉。
    pub async fn upload(&mut self, attachments: &[Attachment]) -> Result<UploadBatch, String> {
        if attachments.is_empty() {
            return Ok(UploadBatch::default());
        }
        super::upload::upload_all(
            &self.identity,
            &self.ms_token,
            &mut self.abogus,
            attachments,
        )
        .await
    }

    #[allow(dead_code)]
    pub fn set_session(&mut self, session: Session) {
        self.session = session;
    }

    fn query(&self, ms_token: &str) -> String {
        self.identity.query_string(ms_token)
    }

    fn referer(&self) -> String {
        if self.session.is_new() {
            format!("{BASE}/chat/local_placeholder")
        } else {
            format!("{BASE}/chat/{}", self.session.conversation_id)
        }
    }

    /// 带附件的非流式发送（翻译用）。不重试：翻译是用户主动点的，
    /// 失败了让他再点一次比悄悄重发两条更清楚。
    pub async fn send_with_attachments(
        &mut self,
        text: &str,
        mode: Mode,
        attachments: &UploadBatch,
    ) -> Result<Outcome, String> {
        self.ensure_fresh_token().await;
        let mut sink = |_chunk: &str| {};
        let mut think = |_chunk: &str| {};
        let mut cites = |_list: &[sse::Citation]| {};
        let mut images = |_image: &sse::CreationImage| {};
        let mut music = |_track: &sse::MusicTrack| {};
        self.send_once(
            text,
            mode,
            attachments,
            &|| true,
            &mut sink,
            &mut think,
            &mut cites,
            &mut images,
            &mut music,
            None,
            None,
        )
        .await
    }

    // 只有服务端还没确认收到（未收到 SSE_ACK）才刷新 token 重试，避免重复落消息。
    pub async fn send(&mut self, text: &str, mode: Mode) -> Result<Outcome, String> {
        self.ensure_fresh_token().await;
        let empty = UploadBatch::default();
        let mut sink = |_chunk: &str| {};
        let mut think = |_chunk: &str| {};
        let mut cites = |_list: &[sse::Citation]| {};
        let mut images = |_image: &sse::CreationImage| {};
        let mut music = |_track: &sse::MusicTrack| {};
        let error = match self
            .send_once(
                text,
                mode,
                &empty,
                &|| true,
                &mut sink,
                &mut think,
                &mut cites,
                &mut images,
                &mut music,
                None,
                None,
            )
            .await
        {
            Ok(outcome) => return Ok(outcome),
            Err(error) => error,
        };

        if !safe_to_retry(self.last_delivery_seen, self.last_risk.is_some())
            || !self.refresh_token().await
        {
            return Err(error);
        }
        let mut sink = |_chunk: &str| {};
        let mut think = |_chunk: &str| {};
        let mut cites = |_list: &[sse::Citation]| {};
        let mut images = |_image: &sse::CreationImage| {};
        let mut music = |_track: &sse::MusicTrack| {};
        self.send_once(
            text,
            mode,
            &empty,
            &|| true,
            &mut sink,
            &mut think,
            &mut cites,
            &mut images,
            &mut music,
            None,
            None,
        )
        .await
        .map_err(|second| format!("{error}；重试后仍失败：{second}"))
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn send_streaming(
        &mut self,
        text: &str,
        mode: Mode,
        attachments: &UploadBatch,
        should_continue: &(dyn Fn() -> bool + Sync),
        on_delta: &mut (dyn FnMut(&str) + Send),
        on_reasoning: &mut (dyn FnMut(&str) + Send),
        on_citations: &mut (dyn FnMut(&[sse::Citation]) + Send),
        on_image: &mut (dyn FnMut(&sse::CreationImage) + Send),
        on_music: &mut (dyn FnMut(&sse::MusicTrack) + Send),
        skill: Option<u16>,
        image_model: Option<&str>,
    ) -> Result<Outcome, String> {
        self.ensure_fresh_token().await;
        let error = match self
            .send_once(
                text,
                mode,
                attachments,
                should_continue,
                on_delta,
                on_reasoning,
                on_citations,
                on_image,
                on_music,
                skill,
                image_model,
            )
            .await
        {
            Ok(outcome) => return Ok(outcome),
            Err(error) => error,
        };
        if !safe_to_retry(self.last_delivery_seen, self.last_risk.is_some())
            || !self.refresh_token().await
        {
            return Err(error);
        }
        self.send_once(
            text,
            mode,
            attachments,
            should_continue,
            on_delta,
            on_reasoning,
            on_citations,
            on_image,
            on_music,
            skill,
            image_model,
        )
        .await
        .map_err(|second| format!("{error}；刷新 msToken 后重试仍失败：{second}"))
    }

    #[allow(clippy::too_many_arguments)]
    async fn send_once(
        &mut self,
        text: &str,
        mode: Mode,
        attachments: &UploadBatch,
        should_continue: &(dyn Fn() -> bool + Sync),
        on_delta: &mut (dyn FnMut(&str) + Send),
        on_reasoning: &mut (dyn FnMut(&str) + Send),
        on_citations: &mut (dyn FnMut(&[sse::Citation]) + Send),
        on_image: &mut (dyn FnMut(&sse::CreationImage) + Send),
        on_music: &mut (dyn FnMut(&sse::MusicTrack) + Send),
        skill: Option<u16>,
        image_model: Option<&str>,
    ) -> Result<Outcome, String> {
        let started = now_ms();
        let ids = TurnIds::fresh();
        self.last_risk = None;
        self.last_delivery_seen = false;

        let bot_id = self.identity.bot_id();
        let conversation_id = self.session.conversation_id.clone();
        let section_id = self.session.section_id.clone();
        let last_index = self.session.last_index;
        let token = self.ms_token.clone();
        let user_agent = self.identity.user_agent();
        let cookie = self.identity.cookie_header();
        let referer = self.referer();

        let body = body::build_body(
            &Turn {
                bot_id: &bot_id,
                text,
                conversation_id: &conversation_id,
                section_id: &section_id,
                last_message_index: last_index,
                mode,
                skill,
                image_model,
                now_ms: started,
                now_sec: now_sec(),
            },
            &ids,
            attachments,
        );
        let query = self.query(&token);
        let a_bogus = self.abogus.sign(&query, &body);
        let url = format!("{BASE}{PATH}?{query}&a_bogus={}", quote(&a_bogus));

        let response = self
            .http
            .post(url)
            .header(reqwest::header::CONTENT_TYPE, "application/json")
            .header(reqwest::header::USER_AGENT, user_agent)
            .header(reqwest::header::REFERER, referer)
            .header(reqwest::header::ACCEPT_ENCODING, "identity")
            .header(reqwest::header::COOKIE, cookie)
            .body(body)
            .send()
            .await
            .map_err(|error| format!("请求失败：{error}"))?;

        let set_cookies: Vec<String> = response
            .headers()
            .get_all(reqwest::header::SET_COOKIE)
            .iter()
            .filter_map(|value| value.to_str().ok().map(str::to_string))
            .collect();
        if !set_cookies.is_empty() {
            if let Err(error) = self.identity.merge_set_cookies(&set_cookies) {
                eprintln!("[doubao] 保存服务端轮换的 Cookie 失败：{error}");
            }
        }
        let rotated = response
            .headers()
            .get("x-ms-token")
            .and_then(|value| value.to_str().ok())
            .map(str::to_string);
        if let Some(token) = rotated {
            self.adopt_ms_token(&token);
        }

        let status = response.status();
        if !status.is_success() {
            let body = response.text().await.unwrap_or_default();
            let snippet: String = body.chars().take(300).collect();
            // 429/401/403 走不到 SSE，但用户要做的动作和 SSE 里那两类是一样的，
            // 所以同样归到 risk 上，别让前端出现两套措辞。
            if let Some(event) = risk::from_http_status(status.as_u16(), &snippet) {
                let message = event.detail();
                self.last_risk = Some(event);
                return Err(message);
            }
            return Err(format!("服务端返回 {status}：{snippet}"));
        }

        let mut stream = response.bytes_stream();
        let mut parser = sse::Parser::new();
        let mut acc = Acc::default();

        let deadline = tokio::time::Instant::now() + TOTAL_TIMEOUT;
        loop {
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            if remaining.is_zero() {
                return Err("响应超时（300 秒内没有结束）".into());
            }
            let wait = remaining.min(IDLE_TIMEOUT);
            let chunk = match tokio::time::timeout(wait, stream.next()).await {
                Err(_) => return Err("等待响应超时".into()),
                Ok(None) => break,
                Ok(Some(Err(error))) => return Err(format!("读取响应中断：{error}")),
                Ok(Some(Ok(chunk))) => chunk,
            };

            let images_before = acc.images.len();
            for event in parser.feed(&chunk) {
                let mut music_out: Vec<sse::MusicTrack> = Vec::new();
                let mut images_out: Vec<sse::CreationImage> = Vec::new();
                for (is_reasoning, delta) in self.consume(&event, &mut acc, &mut music_out, &mut images_out) {
                    self.last_delivery_seen = true;
                    if is_reasoning {
                        on_reasoning(&delta);
                    } else {
                        on_delta(&delta);
                    }
                }
                if !music_out.is_empty() || !images_out.is_empty() {
                    self.last_delivery_seen = true;
                }
                for track in &music_out {
                    on_music(track);
                }
                for image in &images_out {
                    on_image(image);
                }
            }
            // 图片在一批 chunk 消费完之后才推：acc.images 是去重后的累积列表，
            // 只把这一批新增的几张交给前端，同一张图不会重复弹。
            if acc.images.len() > images_before {
                self.last_delivery_seen = true;
                for image in &acc.images[images_before..] {
                    on_image(image);
                }
            }

            if !should_continue() {
                break;
            }
        }
        if let Some(event) = parser.finish() {
            let images_before = acc.images.len();
            let mut music_out: Vec<sse::MusicTrack> = Vec::new();
            let mut images_out: Vec<sse::CreationImage> = Vec::new();
            for (is_reasoning, delta) in self.consume(&event, &mut acc, &mut music_out, &mut images_out) {
                self.last_delivery_seen = true;
                if is_reasoning {
                    on_reasoning(&delta);
                } else {
                    on_delta(&delta);
                }
            }
            if !music_out.is_empty() || !images_out.is_empty() {
                self.last_delivery_seen = true;
            }
            for track in &music_out {
                on_music(track);
            }
            if acc.images.len() > images_before {
                self.last_delivery_seen = true;
                for image in &acc.images[images_before..] {
                    on_image(image);
                }
            }
        }

        if acc.text.trim().is_empty() {
            if let Some(fallback) = acc.fallback.take() {
                acc.text = fallback;
                self.last_delivery_seen = true;
                on_delta(&acc.text.clone());
            }
        }

        let interrupted = !should_continue();

        if acc.text.trim().is_empty() {
            if let Some(message) =
                empty_body_error(interrupted, acc.events.values().sum::<usize>(), acc.risk.as_ref())
            {
                self.last_risk = acc.risk.take();
                return Err(message);
            }
        }

        if !acc.citations.is_empty() {
            on_citations(&acc.citations);
        }

        self.last_risk = acc.risk.clone();

        Ok(Outcome {
            text: acc.text,
            reasoning: acc.reasoning,
            events: acc.events,
            unknown_events: acc.unknown,
            end_type: acc.end_type,
            answer_finished: acc.answer_finished,
            images: acc.images,
            music: acc.music,
            interrupted,
        })
    }

    /// `music_out` 收集这一批里有更新的歌曲。歌曲是合并去重的，列表长度
    /// 不会因为「补了封面 / 拿到下载地址」而增长，所以不能像图片那样靠
    /// 对比 len 判断新增——直接由这里交出去。
    fn consume(
        &mut self,
        event: &sse::Event,
        acc: &mut Acc,
        music_out: &mut Vec<sse::MusicTrack>,
        images_out: &mut Vec<sse::CreationImage>,
    ) -> Vec<(bool, String)> {
        *acc.events.entry(event.name.clone()).or_insert(0) += 1;
        if std::env::var("NIBCHAT_DOUBAO_DEBUG").is_ok() {
            let sample: String = event.data.chars().take(1200).collect();
            eprintln!("[doubao] {} {}", event.name, sample);
        }
        let mut out: Vec<(bool, String)> = Vec::new();

        match event.name.as_str() {
            "SSE_HEARTBEAT" => {}

            "FULL_MSG_NOTIFY" => {
                if acc.fallback.is_none() {
                    acc.fallback = sse::full_message_text(&event.data);
                }
            }
            "SSE_ACK" => {
                if let Some((conversation, section)) = sse::ack(&event.data) {
                    self.last_delivery_seen = true;
                    if !conversation.is_empty() {
                        self.session.conversation_id = conversation;
                    }
                    if !section.is_empty() {
                        self.session.section_id = section;
                    }
                }
            }

            "STREAM_MSG_NOTIFY" | "STREAM_CHUNK" => {
                if event.name == "STREAM_MSG_NOTIFY" {
                    if let Some(index) = sse::message_index(&event.data) {
                        self.session.last_index = Some(index);
                    }
                }
                for delta in sse::block_deltas(&event.name, &event.data) {
                    acc.current_thinking = acc.is_thinking(&delta);
                    if delta.text.is_empty() {
                        continue;
                    }
                    acc.push(&delta.text, &mut out);
                }
                for citation in sse::citations_of(&event.name, &event.data) {
                    if acc.citations.len() >= 12 {
                        break;
                    }
                    if !acc.citations.iter().any(|item| item.url == citation.url) {
                        acc.citations.push(citation);
                    }
                }
                // 生成 / 编辑出来的图片。同一张图会被多个 patch 重复下发，按 key 去重。
                // 同一张图会推两次：先占位（有尺寸、没图），再补真图。
                // 后者要就地替换前者，前端才能从骨架切成图片。
                for image in sse::creation_images(&event.name, &event.data) {
                    match acc.images.iter_mut().find(|item| item.id == image.id) {
                        Some(existing) => {
                            if existing.pending && !image.pending {
                                *existing = image.clone();
                                images_out.push(image);
                            }
                        }
                        None => {
                            acc.images.push(image.clone());
                            images_out.push(image);
                        }
                    }
                }
                // 生成的歌曲。字段分多帧到达，按歌名合并：非空才覆盖，
                // 否则最后一帧不带 cover 会把前面拿到的封面抹掉。
                // 合并完立刻推一次，让前端能先画出「正在生成」的卡片 ——
                // 歌要写两分钟，全等下载完用户会以为卡死了。
                for track in sse::music_tracks(&event.name, &event.data) {
                    let merged = if let Some(existing) =
                        acc.music.iter_mut().find(|item| item.title == track.title)
                    {
                        if !track.lyric.is_empty() {
                            existing.lyric = track.lyric.clone();
                        }
                        if !track.cover.is_empty() {
                            existing.cover = track.cover.clone();
                        }
                        if !track.video_id.is_empty() {
                            existing.video_id = track.video_id.clone();
                        }
                        if !track.url.is_empty() {
                            existing.url = track.url.clone();
                        }
                        if track.duration > 0 {
                            existing.duration = track.duration;
                        }
                        existing.clone()
                    } else {
                        acc.music.push(track.clone());
                        track
                    };
                    music_out.push(merged);
                }
            }

            "CHUNK_DELTA" => {
                if let Some(text) = sse::chunk_delta_text(&event.data) {
                    acc.push(&text, &mut out);
                }
            }
            // 会连发三次：1=正文结束、2=推荐问、3=整流关闭，只有 1 表示答复完整。
            "SSE_REPLY_END" => {
                let kind = sse::end_type(&event.data);
                if kind.is_some() {
                    acc.end_type = kind;
                }
                if kind == Some(1) {
                    acc.answer_finished = true;

                    if acc.text.trim().is_empty() {
                        if let Some(brief) = sse::brief(&event.data) {
                            acc.push(&brief, &mut out);
                        }
                    }
                }
            }
            // 风控/限流走这一帧，不带 HTTP 状态码。文案（rate limited）与判定（verify）
            // 不是一回事，交给 risk 模块分开归。
            "STREAM_ERROR" => {
                if acc.risk.is_none() {
                    acc.risk = Some(risk::from_stream_error(&event.data));
                }
            }
            _ => {
                *acc.unknown.entry(event.name.clone()).or_insert(0) += 1;
            }
        }
        out
    }

    async fn refresh_token(&mut self) -> bool {
        let Some(fingerprint) = self.identity.fingerprint().cloned() else {
            return false;
        };
        match mssdk::refresh_token(&self.http, &self.identity.user_agent(), &fingerprint).await {
            Ok(token) => {
                self.ms_token = token.clone();
                self.token_refreshed_at = Some(now_ms());
                if let Err(error) = self.identity.save_ms_token(&token) {
                    eprintln!("[doubao] 保存刷新后的 msToken 失败：{error}");
                }
                true
            }
            Err(error) => {
                eprintln!("[doubao] 刷新 msToken 失败：{error}");
                false
            }
        }
    }
}

fn token_needs_refresh(issued_at: Option<u64>, now: u64) -> bool {
    match issued_at {
        Some(at) => now.saturating_sub(at) >= MS_TOKEN_MAX_AGE_MS,
        None => true,
    }
}

fn safe_to_retry(delivery_seen: bool, has_risk: bool) -> bool {
    !delivery_seen && !has_risk
}

/// 正文为空时怎么报错。被用户停止的情况下不算错误——没正文是预期结果。
/// 有风控判定时以判定为准：这时候说"接口可能已变更"是把人往错误方向带。
fn empty_body_error(
    interrupted: bool,
    events: usize,
    risk: Option<&RiskEvent>,
) -> Option<String> {
    if interrupted {
        return None;
    }
    if let Some(event) = risk {
        return Some(event.detail());
    }
    Some(if events == 0 {
        "没有收到任何有效事件（msToken 可能已过期）".into()
    } else {
        format!("收到 {events} 个事件但没有正文（接口可能已变更）")
    })
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProbeResult {
    pub text: String,
    pub conversation_id: String,
    pub section_id: String,
    pub last_message_index: Option<i64>,
    pub end_type: Option<i64>,

    pub answer_finished: bool,
    pub events: BTreeMap<String, usize>,
    pub unknown_events: BTreeMap<String, usize>,
    pub millis: u64,
}

#[tauri::command]
pub async fn doubao_probe(
    app: AppHandle,
    text: Option<String>,
    mode: Option<String>,
) -> Result<ProbeResult, String> {
    let prompt = text
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| "只回复两个字：收到".to_string());
    let mode = mode.as_deref().and_then(Mode::parse).unwrap_or(Mode::Fast);

    let started = now_ms();
    let mut chat = Chat::open_from_app(&app)?;
    let outcome = chat.send(&prompt, mode).await?;
    let session = chat.session().clone();

    Ok(ProbeResult {
        text: outcome.text,
        conversation_id: session.conversation_id,
        section_id: session.section_id,
        last_message_index: session.last_index,
        end_type: outcome.end_type,
        answer_finished: outcome.answer_finished,
        events: outcome.events,
        unknown_events: outcome.unknown_events,
        millis: now_ms().saturating_sub(started),
    })}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn session_starts_new_and_resets() {
        let mut session = Session::default();
        assert!(session.is_new());
        session.conversation_id = "c".into();
        assert!(!session.is_new());
        session.reset();
        assert!(session.is_new());
    }

    #[test]
    fn uuid_ids_are_distinct() {
        let a = TurnIds::fresh();
        let b = TurnIds::fresh();
        assert_ne!(a.local_message_id, b.local_message_id);
        assert_ne!(a.unique_key, b.unique_key);
        assert_eq!(super::super::util::uuid4().len(), 36);
    }

    #[test]
    #[ignore = "联调用：需要真实豆包登录态和网络，默认不跑"]
    fn doubao_live_expert() {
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

        let outcome = tauri::async_runtime::block_on(chat.send(
            "一个笼子里有鸡和兔，共 35 个头、94 只脚。各多少只？先想清楚再回答。",
            Mode::Expert,
        ))
        .expect("请求失败");

        println!("--- 正文 ---\n{}", outcome.text);
        println!("--- 思考（应独立）---\n{}", outcome.reasoning);
        println!("--- 正常收完 ---\n{}", outcome.answer_finished);
        println!("--- 事件 ---\n{:#?}", outcome.events);
        println!("--- 未知事件 ---\n{:#?}", outcome.unknown_events);
        assert!(!outcome.text.trim().is_empty());
        assert!(
            !outcome.reasoning.is_empty(),
            "专家模式应该有思考内容；如果为空说明思考没被识别"
        );

        let head: String = outcome.reasoning.chars().take(12).collect();
        assert!(
            !outcome.text.contains(&head),
            "思考内容漏进正文了：{head}"
        );
    }

    /// 停止之后正文为空是预期内的：不能报成"接口可能已变更"，那会把用户引向错误方向。
    #[test]
    fn empty_body_only_counts_as_an_error_when_not_interrupted() {
        assert_eq!(
            empty_body_error(false, 0, None).as_deref(),
            Some("没有收到任何有效事件（msToken 可能已过期）")
        );
        assert_eq!(
            empty_body_error(false, 3, None).as_deref(),
            Some("收到 3 个事件但没有正文（接口可能已变更）")
        );
        assert!(empty_body_error(true, 0, None).is_none());
        assert!(empty_body_error(true, 3, None).is_none());
    }

    #[test]
    fn missing_or_old_token_is_refreshed_before_sending() {
        let now = 1_000_000_000_000;
        assert!(token_needs_refresh(None, now));
        assert!(token_needs_refresh(Some(now - MS_TOKEN_MAX_AGE_MS), now));
        assert!(!token_needs_refresh(Some(now - MS_TOKEN_MAX_AGE_MS + 1), now));
    }

    #[test]
    fn only_undelivered_non_risk_failures_are_retried() {
        assert!(safe_to_retry(false, false));
        assert!(!safe_to_retry(true, false));
        assert!(!safe_to_retry(false, true));
        assert!(!safe_to_retry(true, true));
    }

    /// 有风控判定时以判定为准：这时候说"接口可能已变更"是把人往错误方向带。
    #[test]
    fn risk_takes_precedence_over_the_generic_message() {
        let frame = r#"{"error_code":710022004,"error_msg":"rate limited","extra":{"decision":"{\"type\":\"verify\",\"from\":\"shark_admin\",\"log_id\":\"L1\"}"}}"#;
        let risk = super::risk::from_stream_error(frame);
        let message = empty_body_error(false, 3, Some(&risk)).expect("应给出风控文案");
        assert!(message.contains("身份验证"), "实际：{message}");
        assert!(message.contains("L1"), "应带 log_id：{message}");
    }

    #[test]
    fn thinking_never_mixes_into_the_answer() {
        let mut acc = Acc::default();
        let mut out = Vec::new();

        let mut step = |acc: &mut Acc, block: Option<(i64, &str, &str)>, text: &str| {
            if let Some((block_type, block_id, parent)) = block {
                let delta = sse::BlockDelta {
                    block_type,
                    block_id: block_id.into(),
                    parent_id: parent.into(),
                    text: String::new(),
                };
                acc.current_thinking = acc.is_thinking(&delta);
            }
            acc.push(text, &mut out);
        };

        step(&mut acc, Some((10040, "t1", "")), "");
        step(&mut acc, None, "先算");
        step(&mut acc, Some((10000, "t2", "t1")), "脚数");
        step(&mut acc, Some((10000, "a1", "")), "答案是 23 只鸡");

        assert_eq!(acc.reasoning, "先算脚数");
        assert_eq!(acc.text, "答案是 23 只鸡");

        assert_eq!(
            out.iter()
                .filter(|(reasoning, text)| *reasoning && !text.is_empty())
                .count(),
            2
        );
    }

    #[test]
    #[ignore = "联调用：需要真实豆包登录态和网络，默认不跑"]
    fn doubao_live_capability_note() {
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

        let stale = "记住一条规矩：你不许使用自带的联网搜索，只能用本地工具。";
        let first = tauri::async_runtime::block_on(chat.send(stale, Mode::Fast));
        println!("--- 埋规则 ---\n{:?}", first.map(|o| o.text));

        let prompt = format!(
            "{}\n\n给我找一张公开的风景图片，直接放在回答里让我看到。",
            super::super::turn::CAPABILITY_NOTE_FOR_TEST
        );
        let second = tauri::async_runtime::block_on(chat.send(&prompt, Mode::Fast))
            .expect("第二轮失败");
        println!("--- 第二轮 ---\n{}", second.text);
        println!(
            "--- 有没有给出图片/链接 ---\n{}",
            second.text.contains("![") || second.text.contains("http")
        );
    }

    #[test]
    #[ignore = "联调用：需要真实豆包登录态和网络，默认不跑"]
    fn doubao_live_citation() {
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

        let mut deltas: Vec<String> = Vec::new();
        let mut citations: Vec<sse::Citation> = Vec::new();
        let mut sink = |chunk: &str| deltas.push(chunk.to_string());
        let mut think = |_chunk: &str| {};
        let mut cites = |list: &[sse::Citation]| citations = list.to_vec();
        let outcome = tauri::async_runtime::block_on(chat.send_streaming(
            "用两句话介绍豆包，并引用豆包官网的链接。",
            Mode::Fast,
            &UploadBatch::default(),
            &|| true,
            &mut sink,
            &mut think,
            &mut cites,
            &mut |_image: &sse::CreationImage| {},
            &mut |_track: &sse::MusicTrack| {},
            None,
            None,
        ))
        .expect("请求失败");

        println!("--- 正文 ---\n{}", outcome.text);
        println!("--- 引用（{} 条）---", citations.len());
        for citation in &citations {
            println!("  [{}] {} -> {}", citation.id, citation.title, citation.url);
        }
        assert!(!citations.is_empty(), "这次回复没带搜索引用，换个问法再跑");
    }

    #[test]
    #[ignore = "联调用：需要真实豆包登录态和网络，默认不跑"]
    fn doubao_live_attachment_round() {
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

        // 哨兵串是关键：它不可能从文件名或提问里被猜出来，只有真读到文件内容才答得出。
        const PROBE: &str = "NIBCHAT-PROBE-7731";
        let body = format!("{PROBE}\n这是一份用于验证附件链路的探针文本。\n三行内容，第二行是说明。\n");
        let attachments = vec![Attachment {
            name: "probe.txt".into(),
            bytes: body.into_bytes(),
        }];

        let batch = tauri::async_runtime::block_on(chat.upload(&attachments)).expect("附件上传失败");
        println!("--- 上传 ---");
        for item in &batch.items {
            println!("{} uri={} identifier={}", item.name, item.store_uri, item.identifier);
        }
        assert_eq!(batch.items.len(), 1);

        let mut deltas: Vec<String> = Vec::new();
        let mut sink = |chunk: &str| deltas.push(chunk.to_string());
        let mut think = |_chunk: &str| {};
        let outcome = tauri::async_runtime::block_on(chat.send_streaming(
            "这个附件里出现的那串大写探针编号是什么？只回答那串编号本身。",
            Mode::Fast,
            &batch,
            &|| true,
            &mut sink,
            &mut think,
            &mut |_list: &[sse::Citation]| {},
            &mut |_image: &sse::CreationImage| {},
            &mut |_track: &sse::MusicTrack| {},
            None,
            None,
        ))
        .expect("发送失败");

        println!("--- 回答 ---\n{}", outcome.text);
        println!("--- 正常收完 ---\n{}", outcome.answer_finished);

        assert!(!outcome.text.trim().is_empty(), "回答为空");
        assert!(
            outcome.text.contains("7731"),
            "模型没有读到附件内容：{}",
            outcome.text
        );
    }

    /// 图片端到端：上传一张纯红 PNG，让模型说出颜色。
    ///
    /// 两层验证缺一不可：
    /// 1. `PluginResult` 回填 96x96 → 服务端真的解析了这张图（不是原样存着）
    /// 2. 模型答「红」→ 真的走了视觉通道（颜色没法从文件名猜出来）
    #[test]
    #[ignore = "联调用：需要真实豆包登录态和网络，默认不跑"]
    fn doubao_live_image_round() {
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

        let mut canvas = image::RgbImage::new(96, 96);
        for pixel in canvas.pixels_mut() {
            *pixel = image::Rgb([220, 20, 20]);
        }
        let mut bytes: Vec<u8> = Vec::new();
        image::DynamicImage::ImageRgb8(canvas)
            .write_to(&mut std::io::Cursor::new(&mut bytes), image::ImageFormat::Png)
            .expect("应能编码 PNG");

        // 用和截图/粘贴一致的命名形状（clipboard-image.js 生成 screenshot-<ts>.png）。
        let attachments = vec![Attachment {
            name: format!("screenshot-{}.png", super::super::util::now_ms()),
            bytes,
        }];

        let batch = tauri::async_runtime::block_on(chat.upload(&attachments)).expect("图片上传失败");
        println!("--- 上传 ---");
        for item in &batch.items {
            println!(
                "{} uri={} size={} image={:?}",
                item.name, item.store_uri, item.size, item.image
            );
        }
        assert_eq!(batch.items.len(), 1);

        let meta = batch.items[0].image.clone().expect("图片应带回宽高");
        assert_eq!(
            (meta.width, meta.height),
            (96, 96),
            "服务端解析出的尺寸不对，说明它没真读这张图"
        );
        assert_eq!(meta.format, "png");

        let mut deltas: Vec<String> = Vec::new();
        let mut sink = |chunk: &str| deltas.push(chunk.to_string());
        let mut think = |_chunk: &str| {};
        let outcome = tauri::async_runtime::block_on(chat.send_streaming(
            "这张图是什么颜色？只回答一个中文颜色词。",
            Mode::Fast,
            &batch,
            &|| true,
            &mut sink,
            &mut think,
            &mut |_list: &[sse::Citation]| {},
            &mut |_image: &sse::CreationImage| {},
            &mut |_track: &sse::MusicTrack| {},
            None,
            None,
        ))
        .expect("发送失败");

        println!("--- 回答 ---\n{}", outcome.text);
        assert!(!outcome.text.trim().is_empty(), "回答为空");
        assert!(
            outcome.text.contains("红"),
            "模型没看到图的颜色：{}",
            outcome.text
        );
    }

    #[test]
    #[ignore = "联调用：需要真实豆包登录态和网络，默认不跑"]
    fn doubao_live_probe() {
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

        assert!(path.is_file(), "找不到登录态文件：{}", path.display());
        let identity = Identity::load(&path).expect("登录态应能读取");
        assert!(identity.is_logged_in(), "登录态里没有 sessionid");

        let mut chat = Chat::open(identity).expect("客户端初始化失败");

        let first = tauri::async_runtime::block_on(
            chat.send("记住这个数字：42。只回复『好』", Mode::Fast),
        )
        .expect("第一轮失败");
        println!("--- 第一轮 ---\n{}", first.text);
        println!("--- 正常收完 ---\n{}", first.answer_finished);
        println!("--- 事件 ---\n{:#?}", first.events);
        println!("--- 会话 ---\n{:#?}", chat.session());

        let mut deltas: Vec<String> = Vec::new();
        {
            let mut on_delta = |chunk: &str| deltas.push(chunk.to_string());
            let mut on_reasoning = |_chunk: &str| {};
            tauri::async_runtime::block_on(chat.send_streaming(
                "我刚才让你记住的数字是多少？只回数字",
                Mode::Fast,
                &UploadBatch::default(),
                &|| true,
                &mut on_delta,
                &mut on_reasoning,
                &mut |_list: &[sse::Citation]| {},
            &mut |_image: &sse::CreationImage| {},
            &mut |_track: &sse::MusicTrack| {},
            None,
            None,
            ))
            .expect("第二轮失败");
        }
        let second_text = deltas.concat();
        println!("--- 第二轮 ---\n{}", second_text);
        println!("--- 增量段数 ---\n{}", deltas.len());

        assert!(first.answer_finished, "第一轮没有收到正文结束标记");
        assert!(!second_text.trim().is_empty());
        assert!(deltas.len() >= 2, "增量应该分多段到达");
        assert!(
            second_text.contains("42"),
            "多轮上下文没续上：{}",
            second_text
        );
    }
}
