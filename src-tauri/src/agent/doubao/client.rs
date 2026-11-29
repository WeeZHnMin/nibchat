use std::collections::BTreeMap;
use std::time::Duration;

use futures_util::StreamExt;
use serde::Serialize;
use tauri::AppHandle;

use super::body::{self, Mode, Turn, TurnIds};
use super::identity::{Identity, QUERY_KEYS};
use super::mssdk;
use super::sign::Abogus;
use super::sse;
use super::util::{now_ms, now_sec, quote, urlencode};

pub const BASE: &str = "https://www.doubao.com";
pub const PATH: &str = "/chat/completion";

const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const IDLE_TIMEOUT: Duration = Duration::from_secs(120);
const TOTAL_TIMEOUT: Duration = Duration::from_secs(300);

#[derive(Clone, Debug, Default)]
pub struct Session {
    pub conversation_id: String,
    pub section_id: String,
    pub last_index: Option<i64>,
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
    http: reqwest::Client,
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
        let http = reqwest::Client::builder()
            .connect_timeout(CONNECT_TIMEOUT)
            .build()
            .map_err(|error| format!("初始化 HTTP 客户端失败：{error}"))?;
        let abogus = Abogus::new(ua);
        Ok(Self {
            identity,
            session: Session::default(),
            abogus,
            ms_token,
            http,
        })
    }

    pub fn open_from_app(app: &AppHandle) -> Result<Self, String> {
        Self::open(Identity::load_from_app(app)?)
    }

    pub fn session(&self) -> &Session {
        &self.session
    }

    #[allow(dead_code)]
    pub fn set_session(&mut self, session: Session) {
        self.session = session;
    }

    fn query(&self, ms_token: &str) -> String {
        let mut pairs: Vec<(String, String)> = QUERY_KEYS
            .iter()
            .map(|key| ((*key).to_string(), self.identity.device(key)))
            .collect();
        pairs.push(("msToken".to_string(), ms_token.to_string()));
        let refs: Vec<(&str, &str)> = pairs
            .iter()
            .map(|(key, value)| (key.as_str(), value.as_str()))
            .collect();
        urlencode(&refs)
    }

    fn referer(&self) -> String {
        if self.session.is_new() {
            format!("{BASE}/chat/local_placeholder")
        } else {
            format!("{BASE}/chat/{}", self.session.conversation_id)
        }
    }

    // 只有「一个字都没收到」才刷新 token 重试，否则会在会话里留下两条消息。
    pub async fn send(&mut self, text: &str, mode: Mode) -> Result<Outcome, String> {
        let mut sink = |_chunk: &str| {};
        let mut think = |_chunk: &str| {};
        let mut cites = |_list: &[sse::Citation]| {};
        let error = match self
            .send_once(text, mode, &|| true, &mut sink, &mut think, &mut cites)
            .await
        {
            Ok(outcome) => return Ok(outcome),
            Err(error) => error,
        };

        if !self.refresh_token().await {
            return Err(error);
        }
        let mut sink = |_chunk: &str| {};
        let mut think = |_chunk: &str| {};
        let mut cites = |_list: &[sse::Citation]| {};
        self.send_once(text, mode, &|| true, &mut sink, &mut think, &mut cites)
            .await
            .map_err(|second| format!("{error}；重试后仍失败：{second}"))
    }

    pub async fn send_streaming(
        &mut self,
        text: &str,
        mode: Mode,
        should_continue: &(dyn Fn() -> bool + Sync),
        on_delta: &mut (dyn FnMut(&str) + Send),
        on_reasoning: &mut (dyn FnMut(&str) + Send),
        on_citations: &mut (dyn FnMut(&[sse::Citation]) + Send),
    ) -> Result<Outcome, String> {
        self.send_once(
            text,
            mode,
            should_continue,
            on_delta,
            on_reasoning,
            on_citations,
        )
        .await
    }

    async fn send_once(
        &mut self,
        text: &str,
        mode: Mode,
        should_continue: &(dyn Fn() -> bool + Sync),
        on_delta: &mut (dyn FnMut(&str) + Send),
        on_reasoning: &mut (dyn FnMut(&str) + Send),
        on_citations: &mut (dyn FnMut(&[sse::Citation]) + Send),
    ) -> Result<Outcome, String> {
        let started = now_ms();
        let ids = TurnIds::fresh();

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
                now_ms: started,
                now_sec: now_sec(),
            },
            &ids,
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

        let status = response.status();
        if !status.is_success() {
            let body = response.text().await.unwrap_or_default();
            let snippet: String = body.chars().take(300).collect();
            return Err(match status.as_u16() {
                401 | 403 => "登录态已失效，请重新登录豆包".to_string(),
                429 => "请求过于频繁（被限流），稍后再试".to_string(),
                _ => format!("服务端返回 {status}：{snippet}"),
            });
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

            for event in parser.feed(&chunk) {
                for (is_reasoning, delta) in self.consume(&event, &mut acc) {
                    if is_reasoning {
                        on_reasoning(&delta);
                    } else {
                        on_delta(&delta);
                    }
                }
            }

            if !should_continue() {
                break;
            }
        }
        if let Some(event) = parser.finish() {
            for (is_reasoning, delta) in self.consume(&event, &mut acc) {
                if is_reasoning {
                    on_reasoning(&delta);
                } else {
                    on_delta(&delta);
                }
            }
        }

        if acc.text.trim().is_empty() {
            if let Some(fallback) = acc.fallback.take() {
                acc.text = fallback;
                on_delta(&acc.text.clone());
            }
        }

        let interrupted = !should_continue();

        if acc.text.trim().is_empty() {
            if let Some(message) = empty_body_error(interrupted, acc.events.values().sum::<usize>()) {
                return Err(message);
            }
        }

        if !acc.citations.is_empty() {
            on_citations(&acc.citations);
        }

        Ok(Outcome {
            text: acc.text,
            reasoning: acc.reasoning,
            events: acc.events,
            unknown_events: acc.unknown,
            end_type: acc.end_type,
            answer_finished: acc.answer_finished,
            interrupted,
        })
    }

    fn consume(&mut self, event: &sse::Event, acc: &mut Acc) -> Vec<(bool, String)> {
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
                self.ms_token = token;
                true
            }
            Err(error) => {
                eprintln!("[doubao] 刷新 msToken 失败：{error}");
                false
            }
        }
    }
}

/// 正文为空时怎么报错。被用户停止的情况下不算错误——没正文是预期结果。
fn empty_body_error(interrupted: bool, events: usize) -> Option<String> {
    if interrupted {
        return None;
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
    #[ignore]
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
            empty_body_error(false, 0).as_deref(),
            Some("没有收到任何有效事件（msToken 可能已过期）")
        );
        assert_eq!(
            empty_body_error(false, 3).as_deref(),
            Some("收到 3 个事件但没有正文（接口可能已变更）")
        );
        assert!(empty_body_error(true, 0).is_none());
        assert!(empty_body_error(true, 3).is_none());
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
    #[ignore]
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
    #[ignore]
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
            &|| true,
            &mut sink,
            &mut think,
            &mut cites,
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
    #[ignore]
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
                &|| true,
                &mut on_delta,
                &mut on_reasoning,
                &mut |_list: &[sse::Citation]| {},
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
