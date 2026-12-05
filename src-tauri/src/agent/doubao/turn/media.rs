//! 把生成好的图片和歌曲下载到本地 uploads，再推事件给前端。
//!
//! 图片走后台任务 + 在途计数：收尾前要等计数归零，否则事件会落在
//! `chat://done` 之后被前端丢掉。歌曲则同步等下载完再推，因为一首歌
//! 5~6 MB，等多十几秒换一个能离线播放的文件是值得的。

use tauri::{AppHandle, Emitter, Manager};

use super::super::sse;
use crate::agent::doubao::util;
use crate::tools::mcp::McpManager;

#[derive(Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ImagePayload {
    pub(super) stream_id: String,
    /// 生成任务 id，前端拿它做去重（占位帧和真图共用）。
    pub(super) key: String,
    /// 本地图片的 base64——**界面上的图只从这里渲染**。
    /// 下载失败时为空，前端据此显示占位符。
    pub(super) data: String,
    /// 本地相对路径，留着给「打开本地文件」这类后续能力用。
    pub(super) path: String,
    /// 实际落盘的像素尺寸（真实值）。占位帧是服务端声明的尺寸。
    pub(super) width: i64,
    pub(super) height: i64,
    /// 服务端声明的原图尺寸。比 `width/height` 大就说明我们只拿到了缩略图。
    pub(super) origin_width: i64,
    pub(super) origin_height: i64,
    pub(super) format: String,
    /// 还在生成：只有尺寸，先让界面画出占位卡片。
    pub(super) pending: bool,
    /// 下载/落盘失败。
    pub(super) failed: bool,
    pub(super) error: String,
}

#[derive(Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct MusicPayload {
    pub(super) stream_id: String,
    pub(super) video_id: String,
    pub(super) title: String,
    pub(super) lyric: String,
    /// 封面图地址（远端，前端直接当 <img> 用）。
    pub(super) cover: String,
    /// 本地相对路径，留作记录。
    pub(super) path: String,
    /// 本地绝对路径。前端要 `convertFileSrc` 才能播，所以必须给绝对路径。
    pub(super) abs_path: String,
    pub(super) duration: i64,
    pub(super) failed: bool,
    pub(super) error: String,
}

/// 把生成好的歌下载到 uploads，然后推一条 `chat://music`。
///
/// 这里**同步等下载**而不是像图片那样后台跑：一首歌 5~6 MB，等它落盘再收尾
/// 才不会让事件落在 `chat://done` 之后被前端丢掉。生成本来就要几分钟，
/// 多等十几秒换一个能离线播放的本地文件是值得的。
pub(super) async fn download_and_emit_music(app: &AppHandle, stream_id: &str, track: &sse::MusicTrack) {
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
    util::install_crypto_provider();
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
pub(super) fn spawn_image_download(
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

    util::install_crypto_provider();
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
    let actual = util::image_size(&bytes);
    Ok((path, data, actual))
}
