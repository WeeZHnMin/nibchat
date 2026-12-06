import { marked } from "marked";
import markedKatex from "marked-katex-extension";
import DOMPurify from "dompurify";
import hljs from "highlight.js/lib/common";
import katex from "katex";
import { openResource, safeResourceUrl, showImagePreview } from "./media";

marked.use(markedKatex({ throwOnError: false }));
marked.setOptions({ gfm: true, breaks: true });
marked.use({
  renderer: {
    html({ text }) {
      return text.replaceAll("&", "&amp;").replaceAll("<", "&lt;").replaceAll(">", "&gt;");
    },
  },
});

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

function enhanceImages(container) {
  for (const image of container.querySelectorAll("img")) {
    const url = safeResourceUrl(image.getAttribute("src"), true);
    if (!url) {
      image.remove();
      continue;
    }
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
}

function enhanceTaskLists(container) {
  for (const checkbox of container.querySelectorAll('input[type="checkbox"]')) {
    checkbox.disabled = true;
  }
}

/// 豆包常把矩阵、分段函数写成单 `$` 包裹、中间却带换行的形式。
/// 行内公式的语法不允许跨行，于是整段 LaTeX 原样漏到界面上。
/// 这里把「跨行的 $…$ 环境」升级成 `$$…$$`——display 模式可以跨行。
///
/// 必须用 lookaround 排除 `$$`：否则会把 `$$\n\begin…\end\n$$` 里的
/// 内侧那个 `$` 当成行内公式的起点，包成 `$$ $$ … $$ $$`，反而全乱。
function promoteMultilineMath(text) {
  return text.replace(
    /(?<!\$)\$(?!\$)\s*(\\begin\{([\w*]+)\}[\s\S]*?\\end\{\2\})\s*\$(?!\$)/g,
    (whole, body) => (body.includes("\n") ? `\n$$\n${body}\n$$\n` : whole),
  );
}

/// KaTeX 渲染后同时输出 `<annotation encoding="application/x-tex">`（原始 LaTeX）
/// 和可见的 HTML。浏览器复制走 HTML 那份，粘出来是一串乱码。
///
/// 这里接管 copy：把选区里每个公式换回 LaTeX 源码，再取整体文本。
/// 这样「只选一个公式」和「选中整段带公式的回复」都能拿到原生 LaTeX。
let mathCopyInstalled = false;

function installMathCopy() {
  if (mathCopyInstalled) return;
  mathCopyInstalled = true;

  document.addEventListener("copy", (event) => {
    const selection = window.getSelection();
    if (!selection || selection.isCollapsed || !event.clipboardData) return;

    const fragment = selection.getRangeAt(0).cloneContents();
    const formulas = fragment.querySelectorAll(".katex");
    if (!formulas.length) return;

    let replaced = false;
    for (const node of formulas) {
      const tex = node.dataset.latex;
      if (!tex) continue;
      // 块级公式外面裹着 .katex-display，用父节点判断。
      const display = node.parentElement?.classList.contains("katex-display");
      node.replaceWith(document.createTextNode(display ? `$$${tex}$$` : `$${tex}$`));
      replaced = true;
    }
    if (!replaced) return;

    event.clipboardData.setData("text/plain", fragment.textContent);
    event.preventDefault();
  });
}

/// 用户消息用：只把公式渲染出来，其余保持纯文本。
///
/// 用户输入不该按 Markdown 解释（`#`、`*` 会莫名其妙变成标题和列表），
/// 但他手打的 LaTeX 确实希望看到效果，所以单独走一遍数学替换。
export function renderPlainWithMath(text = "") {
  const container = document.createElement("div");
  const source = promoteMultilineMath(String(text));
  const pattern = /\$\$([\s\S]+?)\$\$|\$([^$\n]+?)\$/g;

  let last = 0;
  let match;
  while ((match = pattern.exec(source))) {
    if (match.index > last) {
      container.append(document.createTextNode(source.slice(last, match.index)));
    }
    const body = (match[1] ?? match[2]).trim();
    const displayMode = match[1] !== undefined;
    const holder = document.createElement("span");
    try {
      holder.innerHTML = katex.renderToString(body, { throwOnError: false, displayMode });
    } catch {
      holder.textContent = match[0];
    }
    container.append(holder);
    last = pattern.lastIndex;
  }
  if (last < source.length) {
    container.append(document.createTextNode(source.slice(last)));
  }
  return container;
}

export function renderMarkdown(text = "", { enhance = true } = {}) {
  const container = document.createElement("div");
  container.className = "markdown-body";
  const source = promoteMultilineMath(String(text));
  const rendered = marked.parse(source, { async: false });

  // DOMPurify 的 mathml profile 会把整个 <math> 子树清掉（包括 annotation），
  // 所以先在一份未消毒的副本上把原始 LaTeX 抽出来，挂到 .katex 的 data-latex 上。
  const draft = document.createElement("div");
  draft.innerHTML = rendered;
  for (const node of draft.querySelectorAll(".katex")) {
    const tex = node.querySelector('annotation[encoding="application/x-tex"]')?.textContent;
    if (tex) node.setAttribute("data-latex", tex);
  }

  container.innerHTML = DOMPurify.sanitize(draft.innerHTML, {
    USE_PROFILES: { html: true, mathml: true },
    ADD_ATTR: ["data-latex"],
  });
  enhanceLinks(container);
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
