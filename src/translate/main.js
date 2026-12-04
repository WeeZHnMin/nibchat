import "./translate.css";
import { invoke } from "@tauri-apps/api/core";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { copyText } from "../ui/clipboard";

/// 语言表。先放常用的；专业版可以扩成完整 ISO 列表。
const LANGUAGES = [
  { code: "auto", label: "自动检测" },
  { code: "zh-CN", label: "中文（简体）" },
  { code: "zh-TW", label: "中文（繁体）" },
  { code: "en", label: "英语" },
  { code: "ja", label: "日语" },
  { code: "ko", label: "韩语" },
  { code: "fr", label: "法语" },
  { code: "de", label: "德语" },
  { code: "ru", label: "俄语" },
  { code: "es", label: "西班牙语" },
];

/// 领域只影响提示词里的语气和术语偏好。
const DOMAINS = [
  { code: "general", label: "通用" },
  { code: "tech", label: "技术" },
  { code: "medical", label: "医学" },
  { code: "legal", label: "法律" },
  { code: "literary", label: "文学" },
];

const state = {
  source: "auto",
  target: "zh-CN",
  domain: "general",
  translating: false,
};

const app = document.querySelector("#translate");

app.innerHTML = `
  <header class="titlebar" data-tauri-drag-region>
    <div class="titlebar-actions">
      <button class="icon-button" id="minimize" title="最小化">−</button>
    </div>
    <div class="titlebar-title" data-tauri-drag-region>翻译</div>
    <div class="titlebar-actions">
      <button class="icon-button" id="close" title="关闭">✕</button>
    </div>
  </header>

  <div class="langbar">
    <button class="lang-button is-auto" id="source-lang"><strong>自动检测</strong> ▾</button>
    <button class="lang-swap" id="swap" title="交换语言">⇄</button>
    <button class="lang-button" id="target-lang"><strong>中文（简体）</strong> ▾</button>
    <span class="lang-spacer"></span>
    <button class="lang-terms" id="terms" title="自定义术语对照">术语库</button>
  </div>

  <main class="panes">
    <section class="pane">
      <div class="pane-head">
        <strong>原文</strong>
        <div class="pane-tools">
          <button class="chip" id="paste">粘贴</button>
          <button class="chip" id="clear">清空</button>
        </div>
      </div>
      <div class="pane-body">
        <textarea class="source" id="source" placeholder="粘贴或输入要翻译的内容…"></textarea>
      </div>
      <div class="pane-foot">
        <span id="count">0 字</span>
        <span>Ctrl+Enter 翻译</span>
      </div>
    </section>

    <section class="pane">
      <div class="pane-head">
        <strong>译文</strong>
        <div class="pane-tools">
          <button class="chip" id="copy" disabled>复制</button>
          <button class="chip" id="speak" disabled>朗读</button>
          <button class="chip" id="redo" disabled>重译</button>
        </div>
      </div>
      <div class="pane-body">
        <div class="output" id="output"><span class="is-empty">译文会出现在这里…</span></div>
      </div>
      <div class="pane-foot">
        <span id="engine">引擎：未选择</span>
        <span id="latency"></span>
      </div>
    </section>
  </main>

  <footer class="composer">
    <button class="domain" id="domain">领域：通用 ▾</button>
    <span class="composer-spacer"></span>
    <button class="primary" id="go" disabled>翻译 <kbd>Ctrl ↵</kbd></button>
  </footer>
`;

const $ = (id) => document.querySelector(`#${id}`);
const sourceEl = $("source");
const outputEl = $("output");
const goButton = $("go");
const copyButton = $("copy");
const speakButton = $("speak");
const redoButton = $("redo");

/// 窗口只在第一次创建时付 WebView2 的启动成本；关闭走隐藏，
/// 二次打开是毫秒级。最小化交给系统，和主窗口一致。
function bindWindow() {
  if (!window.__TAURI_INTERNALS__) return;
  const win = getCurrentWindow();
  $("minimize").addEventListener("click", () => void win.minimize());
  $("close").addEventListener("click", () => void win.hide());
}

function labelOf(list, code) {
  return list.find((item) => item.code === code)?.label ?? code;
}

function renderLanguages() {
  $("source-lang").innerHTML = `<strong>${labelOf(LANGUAGES, state.source)}</strong> ▾`;
  $("source-lang").classList.toggle("is-auto", state.source === "auto");
  $("target-lang").innerHTML = `<strong>${labelOf(LANGUAGES, state.target)}</strong> ▾`;
  $("domain").textContent = `领域：${labelOf(DOMAINS, state.domain)} ▾`;
}

function refresh() {
  const length = sourceEl.value.length;
  $("count").textContent = `${length} 字`;
  goButton.disabled = state.translating || !sourceEl.value.trim();
}

function setOutput(segments) {
  outputEl.replaceChildren();
  if (!segments.length) {
    const empty = document.createElement("span");
    empty.className = "is-empty";
    empty.textContent = "译文会出现在这里…";
    outputEl.append(empty);
    copyButton.disabled = true;
    speakButton.disabled = true;
    redoButton.disabled = true;
    return;
  }
  for (const text of segments) {
    const line = document.createElement("div");
    line.className = "seg";
    line.textContent = text;
    outputEl.append(line);
  }
  copyButton.disabled = false;
  speakButton.disabled = false;
  redoButton.disabled = false;
}

async function runTranslate() {
  const text = sourceEl.value.trim();
  if (!text || state.translating) return;

  state.translating = true;
  goButton.disabled = true;
  goButton.textContent = "翻译中…";
  const started = performance.now();

  try {
    const result = await invoke("translate_text", {
      text,
      source: state.source,
      target: state.target,
      domain: state.domain,
    });
    setOutput(String(result).split(/\n{2,}/).filter(Boolean));
    $("latency").textContent = `${Math.round(performance.now() - started)} ms`;
    $("engine").textContent = "引擎：当前协议模型";
  } catch (error) {
    setOutput([`翻译失败：${error}`]);
  } finally {
    state.translating = false;
    goButton.textContent = "翻译";
    refresh();
  }
}

sourceEl.addEventListener("input", refresh);

$("clear").addEventListener("click", () => {
  sourceEl.value = "";
  setOutput([]);
  refresh();
  sourceEl.focus();
});

$("paste").addEventListener("click", async () => {
  try {
    sourceEl.value = await navigator.clipboard.readText();
  } catch {
    // 拿不到剪贴板就把焦点给输入框，让用户自己按 Ctrl+V。
  }
  refresh();
  sourceEl.focus();
});

$("swap").addEventListener("click", () => {
  if (state.source === "auto") state.source = "en";
  [state.source, state.target] = [state.target, state.source];
  renderLanguages();
});

$("copy").addEventListener("click", () => void copyText(outputEl.innerText));

$("speak").addEventListener("click", () => {
  const text = outputEl.innerText.trim();
  if (!text || !window.speechSynthesis) return;
  const utterance = new SpeechSynthesisUtterance(text);
  utterance.lang = state.target;
  window.speechSynthesis.speak(utterance);
});

$("redo").addEventListener("click", () => void runTranslate());
goButton.addEventListener("click", () => void runTranslate());

document.addEventListener("keydown", (event) => {
  if (event.ctrlKey && event.key === "Enter") {
    event.preventDefault();
    void runTranslate();
  }
  if (event.key === "Escape" && window.__TAURI_INTERNALS__) {
    void getCurrentWindow().hide();
  }
});

bindWindow();
renderLanguages();
refresh();
