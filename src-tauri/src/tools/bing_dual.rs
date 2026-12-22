//! Bing 双部署搜索引擎：同时问 www.bing.com 与 cn.bing.com。
//!
//! 上游 ratatoskr 0.4.1 的 Bing 引擎只请求 www.bing.com，国内网络经常不可达，
//! 导致 web_search 拿不到结果。这里用它的公开 API（参数构造、结果解析、
//! 浏览器会话）实现一个自己的 `Engine`：首次搜索同时竞速两个部署，谁先答就
//! 记住谁；之后只问记住的那个，失效时回退到另一个（对应上游 PR #15 的行为）。

use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use futures_util::stream::{FuturesUnordered, StreamExt};
use ratatoskr::engine::{bing as upstream_bing, browser};
use ratatoskr::engine::{Engine, EngineError, Hit, SearchFuture, SearchRequest};

const INTL: &str = "https://www.bing.com/search";
const CN: &str = "https://cn.bing.com/search";
/// 还没有哪个部署证明自己能应答。
const UNKNOWN: usize = usize::MAX;

pub struct DualBing {
    sessions: browser::Sessions,
    urls: [&'static str; 2],
    preferred: AtomicUsize,
}

impl DualBing {
    pub fn new(timeout: Duration) -> Self {
        Self {
            sessions: browser::Sessions::Fresh(timeout),
            urls: [INTL, CN],
            preferred: AtomicUsize::new(UNKNOWN),
        }
    }

    /// 问记住的部署（没有就同时竞速两个），失败时回退到另一个并记住它。
    async fn ask(&self, req: &SearchRequest) -> Result<Vec<Hit>, EngineError> {
        let preferred = self.preferred.load(Ordering::Relaxed);
        if preferred < self.urls.len() {
            return match self.attempt(self.urls[preferred], req).await {
                Ok(hits) => Ok(hits),
                Err(first) => {
                    let mut failure = first;
                    for (index, url) in self.urls.iter().enumerate().filter(|(i, _)| *i != preferred) {
                        match self.attempt(url, req).await {
                            Ok(hits) => {
                                self.preferred.store(index, Ordering::Relaxed);
                                return Ok(hits);
                            }
                            Err(error) => failure = combine(failure, error),
                        }
                    }
                    Err(failure)
                }
            };
        }

        let mut attempts = FuturesUnordered::new();
        for (index, url) in self.urls.iter().copied().enumerate() {
            attempts.push(async move { (index, self.attempt(url, req).await) });
        }
        let mut failure: Option<EngineError> = None;
        while let Some((index, result)) = attempts.next().await {
            match result {
                Ok(hits) => {
                    self.preferred.store(index, Ordering::Relaxed);
                    return Ok(hits);
                }
                Err(error) => {
                    failure = Some(match failure {
                        Some(seen) => combine(seen, error),
                        None => error,
                    });
                }
            }
        }
        Err(failure.expect("at least one endpoint"))
    }

    async fn attempt(&self, endpoint: &str, req: &SearchRequest) -> Result<Vec<Hit>, EngineError> {
        let (http, family) = self.sessions.open();
        let mut request = http.get(endpoint).query(&upstream_bing::params(req, today()));
        if let Some(language) = req.country.as_deref().and_then(|c| browser::accept_language(c, family)) {
            request = request.header("accept-language", language);
        }
        let reply = request.send().await.map_err(|error| {
            EngineError::Transport(if error.is_timeout() { "timed out".into() } else { error.to_string() })
        })?;
        let status = reply.status().as_u16();
        let headers = reply.headers().clone();
        let body = reply.text().await.map_err(|error| {
            EngineError::Transport(if error.is_timeout() { "timed out".into() } else { error.to_string() })
        })?;
        if !body.contains("b_algo") {
            if let Some(vendor) = ratatoskr::fetch::challenge_vendor(status, &headers, &body) {
                return Err(EngineError::Refused(format!("bot challenge ({vendor})")));
            }
            if status == 202 || browser::is_challenge(&body) {
                return Err(EngineError::Refused("bot challenge".into()));
            }
        }
        if !(200..300).contains(&status) {
            return Err(match status {
                403 | 429 | 503 => EngineError::Refused(format!("HTTP {status}")),
                code => EngineError::Http(code),
            });
        }
        upstream_bing::parse(&body, req.limit)
    }
}

impl Engine for DualBing {
    fn name(&self) -> &'static str {
        "bing"
    }

    fn search<'a>(&'a self, query: &'a str, limit: usize) -> SearchFuture<'a> {
        Box::pin(async move { self.search_request(&SearchRequest::new(query, limit)).await })
    }

    fn search_request<'a>(&'a self, request: &'a SearchRequest) -> SearchFuture<'a> {
        Box::pin(async move { self.ask(request).await })
    }
}

/// 所有部署都失败时的错误：有拒绝就以拒绝为准（触发熔断），否则报最后一个失败。
fn combine(first: EngineError, next: EngineError) -> EngineError {
    if next.is_refusal() {
        next
    } else if first.is_refusal() {
        first
    } else {
        next
    }
}

/// 距 Unix 纪元的整日数：Bing 的年份过滤（filters）用的就是这个。
fn today() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_secs() / 86_400)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bing_is_asked_on_the_chinese_deployment_too() {
        assert!(INTL.contains("www.bing.com"));
        assert!(CN.contains("cn.bing.com"));
    }

    #[test]
    fn refusal_wins_over_other_failures() {
        let refused = EngineError::Refused("bot challenge".into());
        let transport = EngineError::Transport("down".into());
        assert!(matches!(combine(transport.clone(), refused.clone()), EngineError::Refused(_)));
        assert!(matches!(combine(refused, transport.clone()), EngineError::Refused(_)));
        assert!(matches!(combine(transport.clone(), transport), EngineError::Transport(_)));
    }
}
