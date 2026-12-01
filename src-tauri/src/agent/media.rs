//! 跨链路共享的「工具加载图片」队列。
//!
//! MCP 的 `read_media_files` / `render_pdf_pages` 不直接返回图片，而是通过
//! `MediaSink::attach_image` 把路径写进这个队列，由**下一轮**自行消费：
//!
//! - OpenAI 链路读成 `image_url`，作为多模态入参
//! - 豆包链路没有多模态通道，读出来走 `upload_all` 变成 attachment
//!
//! 放在这里而不是某一条链路的模块里，是因为两条链路都要用它。

use std::collections::HashMap;
use std::sync::Mutex;

use tauri::{AppHandle, Manager};

use crate::tools::mcp::files::MediaSink;

/// 每条流待消费的图片路径。
#[derive(Default)]
pub struct QueuedImages(Mutex<HashMap<String, Vec<String>>>);

impl QueuedImages {
    pub(crate) fn push(&self, stream_id: &str, path: String) {
        if let Ok(mut map) = self.0.lock() {
            map.entry(stream_id.to_string()).or_default().push(path);
        }
    }

    pub(crate) fn take(&self, stream_id: &str) -> Vec<String> {
        self.0
            .lock()
            .ok()
            .and_then(|mut map| map.remove(stream_id))
            .unwrap_or_default()
    }

    pub(crate) fn drop_stream(&self, stream_id: &str) {
        if let Ok(mut map) = self.0.lock() {
            map.remove(stream_id);
        }
    }
}

/// 交给 MCP 工具层的图片入口。
pub(crate) struct StreamMedia {
    app: AppHandle,
    stream_id: String,
}

impl StreamMedia {
    pub(crate) fn new(app: AppHandle, stream_id: String) -> Self {
        Self { app, stream_id }
    }
}

impl MediaSink for StreamMedia {
    fn attach_image(&self, path: &str) -> Result<(), String> {
        self.app
            .state::<QueuedImages>()
            .push(&self.stream_id, path.to_string());
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn take_removes_only_that_stream() {
        let queue = QueuedImages::default();
        queue.push("s1", "a.png".into());
        queue.push("s1", "b.png".into());
        queue.push("s2", "c.png".into());

        assert_eq!(queue.take("s1"), vec!["a.png".to_string(), "b.png".to_string()]);
        assert!(queue.take("s1").is_empty(), "取过一次就没了");
        assert_eq!(queue.take("s2"), vec!["c.png".to_string()]);
    }

    #[test]
    fn drop_stream_discards_leftovers() {
        let queue = QueuedImages::default();
        queue.push("s1", "a.png".into());
        queue.drop_stream("s1");
        assert!(queue.take("s1").is_empty());
    }
}
