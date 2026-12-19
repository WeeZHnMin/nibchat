import { Marked } from "marked";
import katex from "katex";

const SENTINEL = "⁠";
const PUNCT = /[\p{P}\p{S}]/u;
const SPACE = /\s/u;

const DISPLAY_INLINE = /^\$\$([\s\S]+?)\$\$/;
const INLINE_MATH = /^\$((?:\\.|[^$\n\\])+?)\$(?!\d)/;
const BLOCK_MATH = /^(\${1,2})\n((?:\\[^]|[^\\])+?)\n\1(?:\n|$)/;

function escapeHtml(text) {
  return text
    .replaceAll("&", "&amp;")
    .replaceAll("<", "&lt;")
    .replaceAll(">", "&gt;");
}

/// 豆包常把矩阵、分段函数写成单 `$` 包裹、中间却带换行的形式。
/// 行内公式的语法不允许跨行，于是整段 LaTeX 原样漏到界面上。
/// 这里把「跨行的 $…$ 环境」升级成 `$$…$$`——display 模式可以跨行。
///
/// 必须用 lookaround 排除 `$$`：否则会把 `$$\n\begin…\end\n$$` 里的
/// 内侧那个 `$` 当成行内公式的起点，包成 `$$ $$ … $$ $$`，反而全乱。
export function promoteMultilineMath(text) {
  return text.replace(
    /(?<!\$)\$(?!\$)\s*(\\begin\{([\w*]+)\}[\s\S]*?\\end\{\2\})\s*\$(?!\$)/g,
    (whole, body) => (body.includes("\n") ? `\n$$\n${body}\n$$\n` : whole),
  );
}

/// 行内公式的边界规则：开 `$` 后、闭 `$` 前不能是空白，闭 `$` 后不能紧跟数字。
/// 这样 `$5 和 $6` 这种金额不会被误认成公式，而中文标点紧邻 `$` 也能正常识别。
export function matchMathAt(source, start = 0) {
  const rest = source.slice(start);
  const display = rest.match(DISPLAY_INLINE);
  if (display && display[1].trim()) {
    return { raw: display[0], body: display[1].trim(), display: true };
  }
  const inline = rest.match(INLINE_MATH);
  if (inline) {
    const body = inline[1];
    if (body.trim() && !SPACE.test(body[0]) && !SPACE.test(body[body.length - 1])) {
      return { raw: inline[0], body: body.trim(), display: false };
    }
  }
  return null;
}

export function renderMathHtml(body, displayMode) {
  try {
    return katex.renderToString(body, {
      displayMode,
      throwOnError: true,
      strict: "ignore",
    });
  } catch {
    return escapeHtml(displayMode ? `$$${body}$$` : `$${body}$`);
  }
}

const mathExtension = {
  name: "inlineMath",
  level: "inline",
  start(src) {
    let index = src.indexOf("$");
    while (index !== -1) {
      if (index === 0 || src[index - 1] !== "\\") return index;
      index = src.indexOf("$", index + 1);
    }
    return undefined;
  },
  tokenizer(src) {
    const match = matchMathAt(src, 0);
    if (!match) return undefined;
    return {
      type: "inlineMath",
      raw: match.raw,
      text: match.body,
      displayMode: match.display,
    };
  },
  renderer(token) {
    return renderMathHtml(token.text, token.displayMode);
  },
};

const blockMathExtension = {
  name: "blockMath",
  level: "block",
  tokenizer(src) {
    const match = src.match(BLOCK_MATH);
    if (!match) return undefined;
    return {
      type: "blockMath",
      raw: match[0],
      text: match[2].trim(),
      displayMode: true,
    };
  },
  renderer(token) {
    return renderMathHtml(token.text, true) + "\n";
  },
};

/// CommonMark 的分隔符规则把中文引号、括号等当作标点，
/// `**“强调”**` 会因为不满足 flanking 条件而原样显示。
/// 在紧邻标点的 `*`/`_`/`~` 标记旁插入不可见的 word joiner（U+2060），
/// 让标记两侧都变成「非标点」，渲染后再统一去掉。
/// 代码块、行内代码、公式、HTML 标签、链接目标、裸 URL 内不处理。
export function protectEmphasis(source) {
  const pieces = [];
  let index = 0;
  const length = source.length;
  const append = (text, end) => {
    pieces.push(text);
    index = end;
  };

  while (index < length) {
    const char = source[index];

    if (char === "\\") {
      append(source.slice(index, index + 2), index + 2);
      continue;
    }

    if (char === "`") {
      const run = source.slice(index).match(/^`+/)[0];
      const close = source.indexOf(run, index + run.length);
      if (close === -1) {
        append(source.slice(index), length);
      } else {
        append(source.slice(index, close + run.length), close + run.length);
      }
      continue;
    }

    if (char === "$") {
      const match = matchMathAt(source, index);
      if (match) {
        append(match.raw, index + match.raw.length);
      } else {
        append(char, index + 1);
      }
      continue;
    }

    if (char === "<") {
      const tag = source.slice(index).match(/^<\/?[a-zA-Z][^>\n]*>|^<[!?][^>\n]*>/);
      if (tag) {
        append(tag[0], index + tag[0].length);
      } else {
        append(char, index + 1);
      }
      continue;
    }

    if (char === "]" && source[index + 1] === "(") {
      let depth = 0;
      let cursor = index + 1;
      while (cursor < length) {
        if (source[cursor] === "(") depth++;
        else if (source[cursor] === ")") {
          depth--;
          if (depth === 0) break;
        }
        cursor++;
      }
      const end = cursor < length ? cursor + 1 : length;
      append(source.slice(index, end), end);
      continue;
    }

    if ((char === "h" || char === "H") && /^https?:\/\//i.test(source.slice(index))) {
      const match = source.slice(index).match(/^https?:\/\/[^\s<>]+/i);
      append(match[0], index + match[0].length);
      continue;
    }

    if (char === "*" || char === "_" || char === "~") {
      let end = index;
      while (end < length && source[end] === char) end++;
      const run = source.slice(index, end);
      if (char === "~" && run.length < 2) {
        append(run, end);
        continue;
      }
      const before = index > 0 ? source[index - 1] : "";
      const after = end < length ? source[end] : "";
      const beforePunct = before !== "" && PUNCT.test(before);
      const afterPunct = after !== "" && PUNCT.test(after);
      const beforeSpace = before === "" || SPACE.test(before);
      const afterSpace = after === "" || SPACE.test(after);
      if (afterPunct && !beforeSpace && !beforePunct) {
        append(run + SENTINEL, end);
      } else if (beforePunct && !afterSpace && !afterPunct) {
        append(SENTINEL + run, end);
      } else {
        append(run, end);
      }
      continue;
    }

    append(char, index + 1);
  }

  return pieces.join("");
}

const parser = new Marked({ gfm: true, breaks: true });
parser.use({
  extensions: [mathExtension, blockMathExtension],
  renderer: {
    html({ text }) {
      return escapeHtml(text);
    },
  },
});

/// 回复里常直接写本地产物文件名（`报告.pdf`、`uploads/out.txt`、`C:\...\a.txt`）。
/// 匹配这些带已知扩展名的路径形 token，返回 [{ start, end, text }]，供前端
/// 把渲染结果里的对应文本节点包成可点击链接（点击后去工作目录定位文件）。
export function findLocalFiles(text) {
  const pattern = new RegExp(
    `(^|[\\s（(\\[【「，,。；;：:、])` +
      `((?:[A-Za-z]:[\\\\/]|[\\\\/])?[^\\s<>"'|？?*\\[\\]()（）【】「」《》,，。；;：:、\`\\n\\\\/]+` +
      `(?:[\\\\/][^\\s<>"'|？?*\\[\\]()（）【】「」《》,，。；;：:、\`\\n\\\\/]+)*` +
      `\\.(?:pdf|docx?|xlsx?|pptx?|odt|rtf|md|txt|log|csv|tsv|json|ya?ml|toml|xml|html?|css|js|mjs|cjs|ts|tsx|jsx|` +
      `py|rs|go|java|kt|c|h|cpp|hpp|cs|php|rb|lua|sql|sh|bat|cmd|ps1|zip|rar|7z|gz|tar|` +
      `png|jpe?g|gif|webp|bmp|svg|mp3|wav|mp4|mov|mkv|webm|flac|m4a|ogg|exe|msi|dll|p12|pem|key))` +
      `(?![.A-Za-z0-9_-])`,
    "gi",
  );
  const hits = [];
  for (const match of text.matchAll(pattern)) {
    const lead = match[1] ?? "";
    const file = match[2] ?? "";
    if (!file) continue;
    const start = match.index + lead.length;
    if (/^https?:\/\//i.test(file) || file.includes("://") || file.startsWith("//")) continue;
    const before = text.slice(0, start);
    if (/[A-Za-z][A-Za-z0-9+.-]*:$/.test(before)) continue;
    if (start > 0 && text[start - 1] === "/") continue;
    if (start >= 2 && text[start - 2] === ":" && text[start - 1] === "/") continue;
    hits.push({ start, end: start + file.length, text: file });
  }
  return hits;
}

export function parseMarkdown(source) {
  const prepared = protectEmphasis(promoteMultilineMath(String(source)));
  return parser.parse(prepared, { async: false }).replaceAll(SENTINEL, "");
}
