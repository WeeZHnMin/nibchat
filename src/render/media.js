import { convertFileSrc, invoke } from "@tauri-apps/api/core";
import { openUrl } from "@tauri-apps/plugin-opener";
import { showContextMenu } from "../ui/context-menu";

export function safeResourceUrl(value, allowImageData = false) {
  if (typeof value !== "string" || !value.trim()) return "";
  if (allowImageData && /^data:image\/(?:png|jpe?g|gif|webp);base64,/i.test(value)) {
    return value;
  }
  try {
    const url = new URL(value, window.location.href);
    const allowed = ["https:", "http:", "blob:", "asset:"].includes(url.protocol);
    return allowed ? url.href : "";
  } catch {
    return "";
  }
}

export async function openResource(value) {
  const url = safeResourceUrl(value, true);
  if (!url) return;
  const protocol = new URL(url, window.location.href).protocol;
  if (protocol === "blob:" || protocol === "data:") {
    downloadResource(url, "attachment");
    return;
  }
  if (!["http:", "https:"].includes(protocol)) return;
  if (!window.__TAURI_INTERNALS__) {
    const opened = window.open(url, "_blank", "noopener,noreferrer");
    if (opened) opened.opener = null;
    return;
  }

  try {
    await invoke("open_external", { url });
    return;
  } catch (error) {
    console.error("open_external 失败：", error);
  }
  try {
    await openUrl(url);
    return;
  } catch (error) {
    console.error("openUrl 也失败：", error);
  }
  try {
    await navigator.clipboard.writeText(url);
    console.warn("两条路都不通，已把链接复制到剪贴板：", url);
  } catch (error) {
    console.error(error);
  }
}

export function downloadResource(value, name = "download") {
  const url = safeResourceUrl(value, true);
  if (!url) return;
  const parsed = new URL(url, window.location.href);
  if (!["blob:", "data:"].includes(parsed.protocol) && parsed.origin !== window.location.origin) {
    void openResource(url);
    return;
  }
  const anchor = document.createElement("a");
  anchor.href = url;
  anchor.download = name;
  anchor.click();
}

function actionButton(label, onClick) {
  const button = document.createElement("button");
  button.type = "button";
  button.className = "media-action";
  button.textContent = label;
  button.addEventListener("click", onClick);
  return button;
}

export function showImagePreview(value, alt = "图片预览", name = "image.png") {
  const url = safeResourceUrl(value, true);
  if (!url) return;
  const overlay = document.createElement("div");
  overlay.className = "image-lightbox";
  overlay.setAttribute("role", "dialog");
  overlay.setAttribute("aria-modal", "true");
  overlay.setAttribute("aria-label", alt);
  const toolbar = document.createElement("div");
  toolbar.className = "lightbox-toolbar";
  toolbar.append(actionButton("关闭", () => overlay.remove()));
  const image = document.createElement("img");
  image.src = url;
  image.alt = alt;
  image.referrerPolicy = "no-referrer";

  image.addEventListener("contextmenu", (event) => {
    event.preventDefault();
    event.stopPropagation();
    showContextMenu(event.clientX, event.clientY, [
      { label: "复制图片", action: () => copyImage(url) },
    ]);
  });

  overlay.append(toolbar, image);
  overlay.addEventListener("click", (event) => {
    if (event.target === overlay) overlay.remove();
  });
  overlay.addEventListener("keydown", (event) => {
    if (event.key === "Escape") overlay.remove();
  });
  document.body.append(overlay);
  overlay.tabIndex = -1;
  overlay.focus();
}

async function copyImage(url) {
  try {
    const response = await fetch(url);
    const blob = await response.blob();
    if (navigator.clipboard?.write && window.ClipboardItem) {
      await navigator.clipboard.write([new ClipboardItem({ [blob.type]: blob })]);
      return;
    }
    await invoke("copy_image_to_clipboard", { png: await blobToBase64(blob) });
  } catch (error) {
    console.error("复制图片失败:", error);
  }
}

function blobToBase64(blob) {
  return new Promise((resolve, reject) => {
    const reader = new FileReader();
    reader.onload = () => {
      const result = String(reader.result);
      resolve(result.slice(result.indexOf(",") + 1));
    };
    reader.onerror = () => reject(reader.error);
    reader.readAsDataURL(blob);
  });
}

function partImageUrl(part) {
  const mime = part.mime || "image/png";
  if (part.data && typeof part.data === "string") {
    return `data:${mime};base64,${part.data}`;
  }
  return safeResourceUrl(part.url, true);
}

export function renderImagePart(part) {
  const figure = document.createElement("figure");
  figure.className = "generated-image";

  // 还在生成：按服务端给的宽高比先占住位置，图到了再原地换成真图。
  if (part.pending) {
    const pending = document.createElement("div");
    pending.className = "image-placeholder is-pending";
    const ratio = part.originWidth && part.originHeight
      ? `${part.originWidth} / ${part.originHeight}`
      : "16 / 9";
    pending.style.aspectRatio = ratio;
    const icon = document.createElement("span");
    icon.className = "image-placeholder-icon";
    icon.textContent = "🖼";
    icon.setAttribute("aria-hidden", "true");
    const text = document.createElement("span");
    text.textContent = "正在生成图片…";
    pending.append(icon, text);
    figure.append(pending);
    return figure;
  }

  const url = partImageUrl(part);
  // 下载失败 / 没有本地数据：只给占位符。
  // 按约定 UI 里不放 CDN 链接，所以这里没有「打开链接」之类的退路可选。
  const unavailable = part.failed === true || !url;

  if (unavailable) {
    const placeholder = document.createElement("div");
    placeholder.className = "image-placeholder";
    const icon = document.createElement("span");
    icon.className = "image-placeholder-icon";
    icon.textContent = "🖼";
    icon.setAttribute("aria-hidden", "true");
    const text = document.createElement("span");
    text.textContent = part.failed
      ? "图片没能下载到本地"
      : "图片不可用";
    placeholder.append(icon, text);
    figure.append(placeholder);

    const caption = document.createElement("figcaption");
    const label = document.createElement("span");
    label.className = "image-label";
    label.textContent = part.name || part.alt || "图片";
    caption.append(label);
    figure.append(caption);
    return figure;
  }

  const preview = document.createElement("button");
  preview.type = "button";
  preview.className = "image-preview-button";
  const image = document.createElement("img");
  image.src = url;
  image.alt = part.alt || part.name || "生成图片";
  image.loading = "lazy";
  image.referrerPolicy = "no-referrer";
  preview.append(image);
  preview.addEventListener("click", () => {
    showImagePreview(url, image.alt, part.name || "image.png");
  });

  // 数据在本地也可能坏掉（base64 截断、磁盘文件缺失），同样退到占位符。
  image.addEventListener("error", () => {
    figure.replaceChildren();
    const placeholder = document.createElement("div");
    placeholder.className = "image-placeholder";
    const icon = document.createElement("span");
    icon.className = "image-placeholder-icon";
    icon.textContent = "🖼";
    icon.setAttribute("aria-hidden", "true");
    const text = document.createElement("span");
    text.textContent = "图片渲染失败";
    placeholder.append(icon, text);
    figure.append(placeholder);
  });

  const caption = document.createElement("figcaption");
  const label = document.createElement("span");
  label.className = "image-label";
  label.textContent = part.name || part.alt || "图片";
  caption.append(label);

  // 尺寸说明。`image_thumb.url` 指向缩略图模板，通常远小于服务端声明的原图，
  // 这种时候必须让用户知道手里这张不能拿去打印。
  const width = Number(part.width) || 0;
  const height = Number(part.height) || 0;
  const originWidth = Number(part.originWidth) || 0;
  const originHeight = Number(part.originHeight) || 0;
  if (width > 0 && height > 0) {
    const isPreview = originWidth > 0 && width * height < originWidth * originHeight;
    const size = document.createElement("span");
    size.className = isPreview ? "image-size image-size--preview" : "image-size";
    size.textContent = isPreview
      ? `预览图 ${width}×${height}（原图 ${originWidth}×${originHeight}）`
      : `${width}×${height}`;
    caption.append(size);
  }

  figure.append(preview, caption);
  return figure;
}

export function formatFileSize(size) {
  if (!Number.isFinite(size) || size <= 0) return "";
  const units = ["B", "KB", "MB", "GB"];
  const index = Math.min(Math.floor(Math.log(size) / Math.log(1024)), units.length - 1);
  return `${(size / 1024 ** index).toFixed(index ? 1 : 0)} ${units[index]}`;
}

/// 生成歌曲的卡片：封面 + 标题 + 时长 + 本地播放器 + 歌词折叠。
///
/// 音频只从本地文件播（`asset://`），所以离线也能听。没落盘时给明确提示，
/// 不暴露远端签名地址——那条链接几天后就会失效。
export function renderMusicPart(part) {
  const card = document.createElement("figure");
  card.className = "generated-music";

  const head = document.createElement("div");
  head.className = "music-head";

  if (part.cover) {
    const cover = document.createElement("img");
    cover.className = "music-cover";
    cover.src = part.cover;
    cover.alt = "";
    cover.loading = "lazy";
    cover.referrerPolicy = "no-referrer";
    head.append(cover);
  }

  const meta = document.createElement("div");
  meta.className = "music-meta";
  const title = document.createElement("div");
  title.className = "music-title";
  title.textContent = part.pending ? "正在生成音乐…" : part.title || "未命名";
  meta.append(title);
  if (part.duration > 0) {
    const total = document.createElement("div");
    total.className = "music-duration";
    const minutes = Math.floor(part.duration / 60);
    const seconds = String(part.duration % 60).padStart(2, "0");
    total.textContent = `${minutes}:${seconds}`;
    meta.append(total);
  }
  head.append(meta);
  card.append(head);

  // 还没落盘：先放一条灰掉的播放条，音频到了再换成真播放器。
  if (part.pending) {
    const bar = document.createElement("div");
    bar.className = "music-pending";
    bar.textContent = "音频生成中，完成后即可播放";
    card.append(bar);
    return card;
  }

  const source = part.absPath ? safeAssetUrl(part.absPath) : "";
  // 老记录只有相对的 `path`、没有 `absPath`（加这个字段之前存的）。
  // 播放器要绝对路径，所以按需向主进程要一次工作目录再拼。
  const legacyPath = !source && !part.failed ? part.path || "" : "";
  if (part.failed || (!source && !legacyPath)) {
    const note = document.createElement("div");
    note.className = "music-unavailable";
    note.textContent = part.failed ? "没能保存到本地，无法播放" : "音频还在准备";
    card.append(note);
  } else {
    const audio = document.createElement("audio");
    audio.className = "music-player";
    audio.controls = true;
    audio.preload = "metadata";
    if (source) {
      audio.src = source;
    } else {
      void resolveLegacyAudio(audio, legacyPath);
    }
    audio.addEventListener("error", () => {
      audio.replaceWith(
        Object.assign(document.createElement("div"), {
          className: "music-unavailable",
          textContent: "音频文件读不出来",
        }),
      );
    });
    card.append(audio);
  }

  if (part.lyric) {
    const details = document.createElement("details");
    details.className = "music-lyric";
    const summary = document.createElement("summary");
    summary.textContent = "歌词";
    const body = document.createElement("pre");
    body.textContent = part.lyric;
    details.append(summary, body);
    card.append(details);
  }

  return card;
}

/// 本地绝对路径 → asset 协议 URL。非 Tauri 环境（浏览器调试）返回空串。
function safeAssetUrl(path) {
  if (typeof path !== "string" || !path) return "";
  try {
    return convertFileSrc(path);
  } catch {
    return "";
  }
}

/// 老记录只有相对路径。向主进程要一次工作目录，拼成绝对路径后交给播放器。
async function resolveLegacyAudio(audio, relative) {
  try {
    const root = await invoke("get_workspace");
    const separator = String(root).includes("\\") ? "\\" : "/";
    const tail = relative.replace(/[\\/]+/g, separator).replace(/^[\\/]+/, "");
    audio.src = convertFileSrc(`${root}${separator}${tail}`);
  } catch {
    audio.replaceWith(
      Object.assign(document.createElement("div"), {
        className: "music-unavailable",
        textContent: "找不到本地音频文件",
      }),
    );
  }
}

export function renderFilePart(part) {
  const card = document.createElement("article");
  card.className = "file-card";
  const badge = document.createElement("div");
  badge.className = "file-badge";
  const extension = (part.name || "FILE").split(".").pop();
  badge.textContent = extension.slice(0, 4).toUpperCase();
  const meta = document.createElement("div");
  meta.className = "file-meta";
  const name = document.createElement("strong");
  name.textContent = part.name || "附件";
  const details = document.createElement("span");
  details.textContent = [part.mime, formatFileSize(part.size)].filter(Boolean).join(" · ");
  meta.append(name, details);

  const savedPath = typeof part.path === "string" ? part.path : "";
  const url = safeResourceUrl(part.url, true);
  const action = actionButton("打开", () => {
    if (savedPath && window.__TAURI_INTERNALS__) {
      invoke("open_workspace_file", { path: savedPath }).catch((error) => {
        console.error("无法打开附件:", error);
      });
      return;
    }
    if (!url) return;
    const parsed = new URL(url, window.location.href);
    if (parsed.origin === window.location.origin) {
      downloadResource(url, part.name || "download");
    } else {
      void openResource(url);
    }
  });
  action.disabled = !savedPath && !url;
  card.append(badge, meta, action);
  return card;
}

export function renderFolderPart(part) {
  const card = document.createElement("article");
  card.className = "file-card";
  const badge = document.createElement("div");
  badge.className = "file-badge";
  badge.textContent = "📁";
  const meta = document.createElement("div");
  meta.className = "file-meta";
  const name = document.createElement("strong");
  name.textContent = part.name || "文件夹";
  const details = document.createElement("span");
  details.textContent = part.fileCount ? `${part.fileCount} 个文件` : "空文件夹";
  meta.append(name, details);

  const action = actionButton("目录", () => {
    const existing = card.querySelector(".folder-tree");
    if (existing) {
      existing.remove();
      return;
    }
    const pre = document.createElement("pre");
    pre.className = "folder-tree";
    pre.textContent = part.tree || "（没有可显示的目录结构）";
    card.append(pre);
  });
  action.disabled = !part.tree;
  card.append(badge, meta, action);
  return card;
}

export function renderCitationsPart(part) {
  const section = document.createElement("section");
  section.className = "citations";
  const title = document.createElement("h2");
  title.textContent = "参考来源";
  const list = document.createElement("div");
  list.className = "citation-list";
  for (const [index, source] of (part.sources || []).entries()) {
    const url = safeResourceUrl(source.url);
    if (!url) continue;
    const button = document.createElement("button");
    button.type = "button";
    button.className = "citation-card";
    const number = document.createElement("span");
    number.className = "citation-number";
    number.textContent = String(source.id || index + 1);
    const content = document.createElement("span");
    content.className = "citation-content";
    const name = document.createElement("strong");
    name.textContent = source.title || new URL(url).hostname;
    const host = document.createElement("small");
    host.textContent = source.snippet || new URL(url).hostname;
    content.append(name, host);
    button.append(number, content);
    button.addEventListener("click", () => void openResource(url));
    list.append(button);
  }
  section.append(title, list);
  return section;
}
