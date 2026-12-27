import DOMPurify from "dompurify";
import hljs from "highlight.js/lib/common";
import katex from "katex";
import { convertFileSrc, invoke } from "@tauri-apps/api/core";
import { openResource, safeResourceUrl, showImagePreview } from "./media";
import {
  findLocalFiles,
  matchMathAt,
  parseMarkdown,
  promoteMultilineMath,
  renderMathHtml,
} from "./markdown-core";

async function copyText(text) {
  if (navigator.clipboard?.writeText) {
    await navigator.clipboard.writeText(text);
    return;
  }
  const textarea = document.createElement("textarea");
  textarea.value = text;
  textarea.style.position = "fixed";
  textarea.style.opacity = "0";
  document.body.append(textarea);
  textarea.select();
  document.execCommand("copy");
  textarea.remove();
}

function enhanceCodeBlocks(container, { skipLast = false } = {}) {
  const pres = [...container.querySelectorAll("pre")];
  pres.forEach((pre, index) => {
    // 流式时最后一个代码块可能还没写完，先保持纯文本，等闭合后再增强。
    if (skipLast && index === pres.length - 1) return;
    const code = pre.querySelector("code");
    if (!code) return;
    const languageClass = [...code.classList].find((name) => name.startsWith("language-"));
    const language = languageClass?.slice(9) || "text";
    code.classList.add("hljs");
    if (hljs.getLanguage(language)) {
      code.innerHTML = hljs.highlight(code.textContent, { language }).value;
    }
    const wrapper = document.createElement("section");
    wrapper.className = "code-block";
    const header = document.createElement("header");
    const label = document.createElement("span");
    label.textContent = language;
    const copy = document.createElement("button");
    copy.type = "button";
    copy.textContent = "复制";
    copy.addEventListener("click", async () => {
      try {
        await copyText(code.textContent);
        copy.textContent = "已复制";
        window.setTimeout(() => { copy.textContent = "复制"; }, 1400);
      } catch (error) {
        console.error("Unable to copy code:", error);
      }
    });
    header.append(label, copy);
    pre.replaceWith(wrapper);
    wrapper.append(header, pre);
  });
}

function enhanceLinks(container) {
  for (const link of container.querySelectorAll("a")) {
    const url = safeResourceUrl(link.getAttribute("href"));
    if (!url || !/^https?:\/\//.test(url)) {
      link.removeAttribute("href");
      continue;
    }
    link.href = url;
    link.target = "_blank";
    link.rel = "noopener noreferrer";
    link.addEventListener("click", (event) => {
      event.preventDefault();
      void openResource(url);
    });
  }
}

/// 把回复正文里提到的本地文件（`报告.pdf`、`uploads/out.txt`）做成可点击的链接：
/// 点击后向后端确认文件在工作目录里的真实位置并在资源管理器中选中。
/// 行内 `code`（模型常把文件名写成 `hello.txt`）也算正文，只有代码块里的不处理。
const SKIP_LOCAL_LINK_SELECTOR =
  "a, pre, .katex, .katex-display, .code-block, button, .file-card, .citation-card";

function enhanceLocalFiles(container) {
  const walker = document.createTreeWalker(container, NodeFilter.SHOW_TEXT, {
    acceptNode(node) {
      const parent = node.parentElement;
      if (!parent || parent.closest(SKIP_LOCAL_LINK_SELECTOR)) return NodeFilter.FILTER_REJECT;
      if (parent.closest("code") && parent.closest(".code-block, pre")) return NodeFilter.FILTER_REJECT;
      if (!/\./.test(node.nodeValue)) return NodeFilter.FILTER_REJECT;
      return NodeFilter.FILTER_ACCEPT;
    },
  });
  const nodes = [];
  while (walker.nextNode()) nodes.push(walker.currentNode);

  for (const node of nodes) {
    const text = node.nodeValue;
    const hits = findLocalFiles(text);
    if (!hits.length) continue;
    const inCode = Boolean(node.parentElement?.closest("code"));
    const fragment = document.createDocumentFragment();
    let cursor = 0;
    for (const hit of hits) {
      if (hit.start < cursor) continue;
      if (hit.start > cursor) {
        fragment.append(document.createTextNode(text.slice(cursor, hit.start)));
      }
      const link = document.createElement("a");
      link.href = "#";
      link.className = inCode ? "local-file-link local-file-link--code" : "local-file-link";
      link.textContent = hit.text;
      link.title = `在资源管理器中打开 ${hit.text}`;
      link.addEventListener("click", (event) => {
        event.preventDefault();
        event.stopPropagation();
        void revealLocalFile(hit.text);
      });
      fragment.append(link);
      cursor = hit.end;
    }
    if (cursor < text.length) fragment.append(document.createTextNode(text.slice(cursor)));
    node.replaceWith(fragment);
  }
}

async function revealLocalFile(text) {
  if (!window.__TAURI_INTERNALS__) return;
  try {
    const resolved = await invoke("probe_workspace_file", { text });
    if (!resolved) {
      console.warn("[local-file] 工作目录里找不到:", text);
      return;
    }
    await invoke("reveal_in_workspace", { path: resolved });
  } catch (error) {
    console.error("[local-file] 打开失败:", error);
  }
}

const IMAGE_EXT = /\.(png|jpe?g|gif|webp|avif|bmp|svg)$/i;
const IMAGE_HOSTS = new Set([
  "images.unsplash.com",
  "i.imgur.com",
  "cdn.pixabay.com",
  "images.pexels.com",
  "picsum.photos",
]);

function looksLikeImage(url) {
  try {
    const parsed = new URL(url);
    return IMAGE_EXT.test(parsed.pathname) || IMAGE_HOSTS.has(parsed.hostname);
  } catch {
    return false;
  }
}

function upgradeImageLinks(container) {
  for (const paragraph of container.querySelectorAll("p")) {
    const link = paragraph.querySelector("a");
    if (!link || paragraph.childElementCount !== 1) continue;
    if (paragraph.textContent.trim() !== link.textContent.trim()) continue;
    const url = link.getAttribute("href");
    if (!url || !looksLikeImage(url)) continue;
    const figure = document.createElement("figure");
    figure.className = "web-image";
    const image = document.createElement("img");
    image.setAttribute("src", url);
    image.alt = "引用的图片";
    const caption = document.createElement("figcaption");
    caption.className = "web-image-url";
    caption.append(link);
    figure.append(image, caption);
    paragraph.replaceWith(figure);
  }
}

const LOCAL_IMAGE_EXT = /\.(png|jpe?g|gif|webp|bmp|svg)$/i;

function looksLikeLocalImage(raw) {
  if (!raw || /^[a-z][a-z0-9+.-]*:/i.test(raw) || raw.startsWith("//")) return false;
  return LOCAL_IMAGE_EXT.test(raw.split(/[?#]/)[0]);
}

function enhanceImages(container) {
  for (const image of container.querySelectorAll("img")) {
    const raw = (image.getAttribute("src") || "").trim();
    if (looksLikeLocalImage(raw)) {
      image.dataset.localSrc = raw;
      void resolveLocalImage(image, raw);
      continue;
    }
    const url = safeResourceUrl(raw, true);
    if (!url) {
      image.remove();
      continue;
    }
    bindImage(image, url);
  }
}

async function resolveLocalImage(image, raw) {
  if (!window.__TAURI_INTERNALS__) {
    image.removeAttribute("src");
    return;
  }
  let absolute = "";
  try {
    absolute = (await invoke("probe_workspace_file", { text: raw })) || "";
  } catch {
    absolute = "";
  }
  if (!absolute) {
    image.dataset.missing = "1";
    image.replaceWith(
      Object.assign(document.createElement("span"), {
        className: "image-missing",
        textContent: `图片不在工作目录里：${raw}`,
      }),
    );
    return;
  }
  let url = "";
  try {
    url = convertFileSrc(absolute);
  } catch {
    url = "";
  }
  if (!url) {
    image.removeAttribute("src");
    return;
  }
  bindImage(image, url);
}

function bindImage(image, url) {
  image.src = url;
  image.loading = "lazy";
  image.referrerPolicy = "no-referrer";
  image.tabIndex = 0;
  image.setAttribute("role", "button");
  const preview = () => showImagePreview(url, image.alt, image.alt || "image.png");
  image.addEventListener("click", preview);
  image.addEventListener("keydown", (event) => {
    if (event.key === "Enter" || event.key === " ") {
      event.preventDefault();
      preview();
    }
  });
}

function enhanceTaskLists(container) {
  for (const checkbox of container.querySelectorAll('input[type="checkbox"]')) {
    checkbox.disabled = true;
  }
}

/// 把一段 DOM（选区 fragment 或消息内容元素）转成适合进剪贴板的纯文本：
/// 公式还原成 `$...$` / `$$...$$`，代码块原样保留，块级结构之间保留换行。
export function domSelectionText(root) {
  const katexToText = (node) => {
    const display = node.dataset?.display === "1" || Boolean(node.closest?.(".katex-display"));
    const tex =
      node.dataset?.latex ||
      node.querySelector?.('annotation[encoding="application/x-tex"]')?.textContent ||
      "";
    if (!tex) return node.textContent ?? "";
    return display ? `\n$$\n${tex}\n$$\n` : `$${tex}$`;
  };

  const out = [];
  let pendingBreak = false;

  const push = (text) => {
    if (!text) return;
    if (pendingBreak && out.length && !out[out.length - 1].endsWith("\n")) out.push("\n");
    pendingBreak = false;
    out.push(text);
  };
  const breakLine = () => {
    if (out.length) pendingBreak = true;
  };

  const walk = (node) => {
    if (node.nodeType === Node.TEXT_NODE) {
      push(node.nodeValue.replace(/\s+/g, " "));
      return;
    }
    if (node.nodeType === Node.DOCUMENT_FRAGMENT_NODE) {
      for (const child of node.childNodes) walk(child);
      return;
    }
    if (node.nodeType !== Node.ELEMENT_NODE) return;

    const el = node;
    if (el.matches("script, style, button, svg, [hidden], .code-block > header")) return;

    if (el.classList.contains("katex")) {
      push(katexToText(el));
      return;
    }

    if (el.classList.contains("katex-display")) {
      const inner = el.querySelector(".katex");
      if (inner) walk(inner);
      return;
    }

    if (el.tagName === "PRE") {
      const code = el.querySelector("code");
      const langClass = [...(code?.classList ?? [])].find((c) => c.startsWith("language-"));
      const lang = langClass ? langClass.slice(9) : "";
      const body = (code?.textContent ?? el.textContent ?? "").replace(/\n$/, "");
      breakLine();
      push(`\`\`\`${lang}\n${body}\n\`\`\``);
      breakLine();
      return;
    }

    if (el.tagName === "BR") {
      push("\n");
      return;
    }

    if (el.tagName === "TR") {
      breakLine();
      const cells = [...el.children].map((cell) => cell.textContent.trim());
      push(cells.join("\t"));
      breakLine();
      return;
    }

    if (el.tagName === "TD" || el.tagName === "TH") {
      for (const child of el.childNodes) walk(child);
      push("\t");
      return;
    }

    const block = /^(P|DIV|LI|UL|OL|H[1-6]|BLOCKQUOTE|SECTION|ARTICLE|HR|TABLE|THEAD|TBODY|FIGURE)$/.test(
      el.tagName,
    );
    if (block) breakLine();
    for (const child of el.childNodes) walk(child);
    if (block) breakLine();
  };

  walk(root);
  if (pendingBreak) out.push("\n");
  return out.join("").replace(/\n{3,}/g, "\n\n").trim();
}

/// 把选区的起止边界扩到所在的 `.katex` / `.katex-display` 祖先 —
/// 并且要扩到**元素之外**（setStartBefore / setEndAfter），只把 container 换成
/// `.katex` 本身再 cloneContents 的话，clone 出来仍只是它的子节点，不含公式元素。
export function expandRangeForMath(range) {
  const expanded = range.cloneRange();
  const expand = (node, start) => {
    let current = node.nodeType === Node.TEXT_NODE ? node.parentElement : node;
    let target = null;
    while (current) {
      if (current.classList?.contains("katex-display") || current.classList?.contains("katex")) {
        target = current;
      }
      current = current.parentElement;
    }
    if (!target) return;
    if (start) expanded.setStartBefore(target);
    else expanded.setEndAfter(target);
  };

  expand(range.startContainer, true);
  expand(range.endContainer, false);
  return expanded;
}

/// KaTeX 同时输出 `<annotation>`（原始 LaTeX）和可见 HTML，浏览器复制走后者，
/// 粘出来是乱码。这里接管 copy，把选区里的公式换回 LaTeX 源码。
let mathCopyInstalled = false;

function installMathCopy() {
  if (mathCopyInstalled) return;
  mathCopyInstalled = true;

  document.addEventListener("copy", (event) => {
    const selection = window.getSelection();
    if (!selection || selection.isCollapsed || !event.clipboardData) return;
    if (!selection.rangeCount) return;

    const fragment = expandRangeForMath(selection.getRangeAt(0)).cloneContents();
    if (!fragment.querySelector(".katex")) return;

    const text = domSelectionText(fragment);
    if (!text) return;
    event.clipboardData.setData("text/plain", text);
    event.preventDefault();
  });
}

/// 用户输入不按 Markdown 解释（`#`、`*` 会变成标题和列表），
/// 但手打的 LaTeX 要看到效果，所以只跑一遍数学替换。
export function renderPlainWithMath(text = "") {
  const container = document.createElement("div");
  const source = promoteMultilineMath(String(text));

  let index = 0;
  while (index < source.length) {
    const found = source.indexOf("$", index);
    if (found === -1) {
      container.append(document.createTextNode(source.slice(index)));
      break;
    }
    const match = matchMathAt(source, found);
    if (!match) {
      container.append(document.createTextNode(source.slice(index, found + 1)));
      index = found + 1;
      continue;
    }
    if (found > index) {
      container.append(document.createTextNode(source.slice(index, found)));
    }
    const holder = document.createElement("span");
    try {
      holder.innerHTML = katex.renderToString(match.body, {
        throwOnError: false,
        displayMode: match.display,
        strict: "ignore",
      });
    } catch {
      holder.textContent = match.raw;
    }
    container.append(holder);
    index = found + match.raw.length;
  }
  return container;
}

export function renderMarkdown(text = "", { enhance = true } = {}) {
  const container = document.createElement("div");
  container.className = "markdown-body";
  const source = promoteMultilineMath(String(text));
  const rendered = parseMarkdown(source);

  // DOMPurify 的 mathml profile 会把整个 <math> 子树清掉（包括 annotation），
  // 所以先在一份未消毒的副本上把原始 LaTeX 抽出来，挂到 .katex 的 data-latex 上。
  const draft = document.createElement("div");
  draft.innerHTML = rendered;
  for (const node of draft.querySelectorAll(".katex")) {
    const tex = node.querySelector('annotation[encoding="application/x-tex"]')?.textContent;
    if (tex) node.setAttribute("data-latex", tex);
    if (node.closest(".katex-display")) node.setAttribute("data-display", "1");
  }

  container.innerHTML = DOMPurify.sanitize(draft.innerHTML, {
    USE_PROFILES: { html: true, mathml: true },
    ADD_ATTR: ["data-latex", "data-display"],
  });
  enhanceLinks(container);
  enhanceLocalFiles(container);
  installMathCopy();
  if (enhance) {
    upgradeImageLinks(container);
    enhanceImages(container);
    enhanceCodeBlocks(container);
  } else {
    // 流式：已闭合的代码块立刻高亮，正在输入的那块（最后一个、fence 未闭合）
    // 先留纯文本，等它写完自然变成高亮块。
    const fences = (source.match(/```/g) ?? []).length;
    enhanceCodeBlocks(container, { skipLast: fences % 2 === 1 });
  }
  enhanceTaskLists(container);
  return container;
}