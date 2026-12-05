import "./translate.css";
import { invoke } from "@tauri-apps/api/core";
import { PanelView } from "../app/views";
import { copyText } from "../ui/clipboard";
import { showContextMenu } from "../ui/context-menu";
// read_clipboard_image 给的是原始 RGBA 像素，得靠它转成真正的 PNG 文件。
import { pixelsToFile } from "../chat/clipboard-image";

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

const DOMAINS = [
  { code: "general", label: "通用" },
  { code: "tech", label: "技术" },
  { code: "medical", label: "医学" },
  { code: "legal", label: "法律" },
  { code: "literary", label: "文学" },
];

/// 术语表：一行「原文 = 译文」，存 localStorage，翻译时整段拼进提示词。
const terms = {
  key: "nibchat.translate.terms",

  raw() {
    try {
      return localStorage.getItem(this.key) ?? "";
    } catch {
      return "";
    }
  },

  entries() {
    return this.raw()
      .split("\n")
      .map((line) => {
        const [source, target] = line.split("=").map((part) => part.trim());
        return source && target ? { source, target } : null;
      })
      .filter(Boolean);
  },

  save(text) {
    try {
      localStorage.setItem(this.key, text);
    } catch {
      // 存不住就只在本次翻译生效，不影响主流程。
    }
  },

  clear() {
    try {
      localStorage.removeItem(this.key);
    } catch {
      /* ignore */
    }
  },
};

/// 历史条目上的时间：今天只显示时分，更早的带上日期。
function formatTime(ms) {
  if (!ms) return "";
  const date = new Date(ms);
  const pad = (value) => String(value).padStart(2, "0");
  const clock = `${pad(date.getHours())}:${pad(date.getMinutes())}`;
  if (date.toDateString() === new Date().toDateString()) return clock;
  return `${date.getMonth() + 1}/${date.getDate()} ${clock}`;
}

function labelOf(list, code) {
  return list.find((item) => item.code === code)?.label ?? code;
}

/// 粗判输入是中文还是英文。够用就行——翻译方向本来就是给用户省一次点击的，
/// 判错了切一下语言对也很快。
function detectScript(text) {
  const cjk = (text.match(/[\u3400-\u9fff]/g) ?? []).length;
  const latin = (text.match(/[a-zA-Z]/g) ?? []).length;
  if (cjk === 0 && latin === 0) return null;
  return cjk >= latin ? "zh" : "en";
}

/// 源语言是「自动检测」时，目标语言要是和输入撞了，就翻到另一边去。
/// 中文进 → 英文出，英文进 → 中文出。
///
/// 只有图片没有文字时判断不了方向，返回空串让后端去处理：
/// 那边会让模型自己看内容决定翻成中文还是英文。
function resolveDirection(text, source, target) {
  if (source !== "auto") return target;
  const script = detectScript(text);
  if (!script) return text.trim() ? target : "";
  const targetIsChinese = target.startsWith("zh");
  if (script === "zh" && targetIsChinese) return "en";
  if (script === "en" && target === "en") return "zh-CN";
  return target;
}

export class TranslateView extends PanelView {
  #state = { source: "auto", target: "zh-CN", domain: "general", translating: false };
  #dom = {};
  /// 待翻译的图片，存 data URL。一次最多 4 张，再多模型也吃不下。
  #images = [];
  #engineConfig = null;
  /// 由 main.js 接上：打开独立的翻译历史页。
  onOpenHistory = null;

  constructor(options) {
    super(options);
    this.#render();
    this.#bind();
  }

  /// 每次切进来把光标放到原文里——这个界面的主操作就是往里粘东西。
  activate() {
    super.activate();
    this.#dom.source.focus();
    this.#refresh();
    void this.#loadEngine();
  }

  /// 从历史页点进来时，把那条记录的原文和译文填回当前视图。
  fill(row) {
    this.#dom.source.value = row.input ?? "";
    this.#images = [];
    this.#renderAttachments();
    this.#refresh();
    this.#setOutput(
      String(row.output ?? "")
        .split(/\n{2,}/)
        .filter(Boolean),
      row.phonetic ?? null,
    );
  }

  /// 每次进来都问一次：用户可能在设置里换了协议或模型。
  async #loadEngine() {
    try {
      this.#engineConfig = await invoke("get_translate_config");
      const engine = await invoke("translate_engine");
      // translate_engine 的 label 已经是给人看的完整串（含协议前缀和强度），
      // 这里不要再拼一次，否则会变成「OpenAI · OpenAI · xxx」。
      const name = engine?.label ?? "未知";
      const tag = engine?.protocol === "doubao" ? "豆包" : "OpenAI";
      this.#dom.engine.textContent = `引擎：${name}`;
      this.#dom.engine.title = "翻译借用当前协议的对话模型，不另配翻译引擎";
      const engineButton = this.element.querySelector("#engine-button");
      if (engineButton) {
        engineButton.textContent = name
          .replace(" · 高", "")
          .replace(" · 中", "")
          .replace(" · 低", "");
      }
      const effortButton = this.element.querySelector("#effort-button");
      if (effortButton) {
        const level = name.endsWith(" · 高")
          ? "高"
          : name.endsWith(" · 中")
            ? "中"
            : name.endsWith(" · 低")
              ? "低"
              : "跟随";
        effortButton.textContent = `强度：${level}`;
      }
    } catch {
      this.#dom.engine.textContent = "引擎：未设置";
    }
  }

  /// 读成 data URL 备用。最多 4 张，再多模型也吃不下，反而拖慢上传。
  async #addImages(files) {
    for (const file of files) {
      if (this.#images.length >= 4) break;
      if (!file.type.startsWith("image/")) continue;
      const data = await new Promise((resolve, reject) => {
        const reader = new FileReader();
        reader.onload = () => resolve(String(reader.result ?? ""));
        reader.onerror = () => reject(new Error("读不了这张图"));
        reader.readAsDataURL(file);
      }).catch(() => "");
      if (data) this.#images.push({ data, name: file.name });
    }
    this.#renderAttachments();
    this.#refresh();
  }

  #renderAttachments() {
    const box = this.element.querySelector("#attachments");
    if (!box) return;
    box.replaceChildren();
    box.hidden = this.#images.length === 0;
    this.#images.forEach((item, index) => {
      const thumb = document.createElement("div");
      thumb.className = "attachment";

      const img = document.createElement("img");
      img.src = item.data;
      img.alt = item.name;
      img.title = "点击放大";

      const remove = document.createElement("button");
      remove.type = "button";
      remove.className = "attachment-remove";
      remove.title = "移除";
      remove.textContent = "✕";
      remove.addEventListener("click", (event) => {
        event.stopPropagation();
        this.#images.splice(index, 1);
        this.#renderAttachments();
        this.#refresh();
      });

      thumb.append(img, remove);
      thumb.addEventListener("click", (event) => {
        if (event.target === remove) return;
        this.#previewImage(item);
      });
      box.append(thumb);
    });
  }

  /// 点缩略图放大看，顺便能复制回剪贴板。
  #previewImage(item) {
    const overlay = document.createElement("div");
    overlay.className = "image-lightbox";

    const img = document.createElement("img");
    img.src = item.data;
    img.alt = item.name;
    img.className = "image-lightbox-img";

    const bar = document.createElement("div");
    bar.className = "image-lightbox-bar";
    const copy = document.createElement("button");
    copy.type = "button";
    copy.className = "image-lightbox-button";
    copy.textContent = "复制图片";
    copy.addEventListener("click", async () => {
      const base64 = item.data.split(",").pop() ?? "";
      try {
        await invoke("copy_image_to_clipboard", { png: base64 });
        copy.textContent = "已复制";
        setTimeout(() => {
          copy.textContent = "复制图片";
        }, 1200);
      } catch (error) {
        copy.textContent = `复制失败`;
        console.error("复制图片失败:", error);
      }
    });

    const close = document.createElement("button");
    close.type = "button";
    close.className = "image-lightbox-button";
    close.textContent = "关闭";
    close.addEventListener("click", () => overlay.remove());

    bar.append(copy, close);
    overlay.append(img, bar);
    overlay.addEventListener("click", (event) => {
      if (event.target === overlay) overlay.remove();
    });
    document.addEventListener(
      "keydown",
      (event) => {
        if (event.key === "Escape" && overlay.isConnected) {
          event.stopPropagation();
          overlay.remove();
        }
      },
      { capture: true, once: true },
    );

    this.element.append(overlay);
  }

  /// 翻译用的模型是独立配置，和聊天室互不影响。
  /// 菜单结构和聊天室那张卡片一致：先豆包两种模式，再列出设置里存过的模型，
  /// 最后给一个「跟随聊天室」。
  async #openEngineMenu() {
    const button = this.element.querySelector("#engine-button");
    const rect = button.getBoundingClientRect();
    button.setAttribute("aria-expanded", "true");

    showContextMenu(rect.left, rect.top - 8, [{ label: "正在获取模型…", disabled: true }], {
      placement: "above",
    });

    let names = [];
    try {
      names = (await invoke("list_saved_models")) ?? [];
    } catch (error) {
      console.error("获取模型列表失败:", error);
    }

    const config = this.#engineConfig ?? { protocol: "", model: "", doubaoMode: "fast", reasoningEffort: "" };
    const entries = [
      {
        label: "豆包 · 快速",
        checked: config.protocol === "doubao" && config.doubaoMode !== "expert",
        action: () => void this.#applyEngine({ ...config, protocol: "doubao", model: "", doubaoMode: "fast" }),
      },
      {
        label: "豆包 · 专家",
        checked: config.protocol === "doubao" && config.doubaoMode === "expert",
        action: () => void this.#applyEngine({ ...config, protocol: "doubao", model: "", doubaoMode: "expert" }),
      },
    ];

    if (names.length) {
      entries.push({ label: "—", disabled: true });
      for (const name of names) {
        entries.push({
          label: name,
          checked: config.protocol === "openai" && config.model === name,
          action: () => void this.#applyEngine({ ...config, protocol: "openai", model: name, doubaoMode: "fast" }),
        });
      }
    }

    // 思考强度和模型各占一个按钮：模型列表很长，混在一个菜单里
    // 强度会被挤到最底下，用户根本翻不到。
    entries.push({ label: "—", disabled: true });
    entries.push({
      label: "跟随聊天室",
      checked: !config.protocol,
      action: () => void this.#applyEngine({ ...config, protocol: "", model: "" }),
    });

    showContextMenu(rect.left, rect.top - 8, entries, { placement: "above" });
    button.setAttribute("aria-expanded", "false");
  }

  /// 强度单独一个菜单，和模型完全分开。
  async #openEffortMenu() {
    const button = this.element.querySelector("#effort-button");
    const rect = button.getBoundingClientRect();
    const config = this.#engineConfig ?? {
      protocol: "",
      model: "",
      doubaoMode: "fast",
      reasoningEffort: "",
    };
    const current = config.reasoningEffort ?? "";
    button.setAttribute("aria-expanded", "true");

    const entries = [
      { value: "", label: "跟随聊天室" },
      { value: "off", label: "关闭" },
      { value: "low", label: "低" },
      { value: "medium", label: "中" },
      { value: "high", label: "高" },
    ].map((item) => ({
      label: item.label,
      checked: current === item.value,
      action: () => void this.#applyEffort(item.value),
    }));

    showContextMenu(rect.left, rect.top - 8, entries, { placement: "above" });
    button.setAttribute("aria-expanded", "false");
  }

  async #applyEffort(value) {
    const config = this.#engineConfig ?? {
      protocol: "",
      model: "",
      doubaoMode: "fast",
      reasoningEffort: "",
    };
    const next = { ...config, reasoningEffort: value };
    try {
      await invoke("set_translate_config", { config: next });
      this.#engineConfig = next;
      await this.#loadEngine();
    } catch (error) {
      console.error("切换思考强度失败:", error);
    }
  }

  async #applyEngine(next) {
    try {
      await invoke("set_translate_config", { config: next });
      this.#engineConfig = next;
      await this.#loadEngine();
    } catch (error) {
      console.error("切换翻译模型失败:", error);
    }
  }

  #render() {
    this.element.innerHTML = `
      <div class="translate-page">
        <header class="translate-header">
          <button class="icon-button" id="translate-back" type="button" aria-label="返回聊天" title="返回聊天">←</button>
          <h1>翻译</h1>
          <span class="translate-spacer"></span>
          <button class="chip" id="history-toggle" type="button" title="翻译历史">历史</button>
        </header>


        <div class="langbar">
          <button class="lang-button is-auto" id="source-lang"><strong>自动检测</strong> ▾</button>
          <button class="lang-swap" id="swap" title="交换语言">⇄</button>
          <button class="lang-button" id="target-lang"><strong>中文（简体）</strong> ▾</button>
          <span class="lang-spacer"></span>
          <button class="lang-terms" id="terms" title="自定义术语对照">术语库</button>
        </div>

        <section class="pane">
          <div class="pane-head">
            <strong>原文</strong>
            <div class="pane-tools">
              <button class="chip" id="attach" title="选图片一起翻译">图片</button>
              <button class="chip" id="paste">粘贴</button>
              <button class="chip" id="clear">清空</button>
            </div>
          </div>
          <div class="pane-body">
            <textarea class="source" id="tr-source" placeholder="粘贴或输入要翻译的内容…"></textarea>
            <div class="attachments" id="attachments" hidden></div>
          </div>
          <div class="pane-foot">
            <span id="count">0 字</span>
            <span>Enter 翻译 · Shift+Enter 换行</span>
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
            <span id="engine">引擎：未设置</span>
            <span id="latency"></span>
          </div>
        </section>

        <footer class="translate-footer">
          <button class="translate-pill" id="engine-button" type="button" aria-haspopup="menu" aria-expanded="false" title="翻译用的模型">模型</button>
          <button class="translate-pill" id="effort-button" type="button" aria-haspopup="menu" aria-expanded="false" title="思考强度">强度</button>
          <button class="translate-pill" id="domain" type="button" aria-haspopup="menu" aria-expanded="false" title="领域">领域：通用</button>
          <input type="file" id="image-input" accept="image/*" multiple hidden />
          <span class="translate-spacer"></span>
          <button class="primary" id="go" disabled>翻译 <kbd>↵</kbd></button>
        </footer>
      </div>
    `;

    const pickDom = (id) => this.element.querySelector(`#${id}`);
    this.#dom = {
      source: pickDom("tr-source"),
      output: pickDom("output"),
      count: pickDom("count"),
      go: pickDom("go"),
      copy: pickDom("copy"),
      speak: pickDom("speak"),
      redo: pickDom("redo"),
      engine: pickDom("engine"),
      latency: pickDom("latency"),
      sourceLang: pickDom("source-lang"),
      targetLang: pickDom("target-lang"),
      domain: pickDom("domain"),
    };
  }

  #bind() {
    const dom = this.#dom;

    // PanelView 只负责隐藏/显示，点按钮进来这件事得自己接。
    this.toggleButton?.addEventListener("click", () => this.manager.toggle(this));

    this.element.querySelector("#translate-back").addEventListener("click", () =>
      this.manager.close(this),
    );

    this.element.querySelector("#history-toggle").addEventListener("click", () => {
      this.onOpenHistory?.();
    });

    // 图片：选完读成 data URL 挂到缩略图条上，翻译时随请求一起发出去。
    this.element.querySelector("#attach").addEventListener("click", () => {
      this.element.querySelector("#image-input").click();
    });
    this.element.querySelector("#image-input").addEventListener("change", (event) => {
      void this.#addImages([...(event.target.files ?? [])]);
      event.target.value = "";
    });

    // Ctrl+V 直接贴图。剪贴板里既有图又有文字时，图走附件，文字照常落进
    // textarea，所以只在真的取到图的时候才 preventDefault。
    dom.source.addEventListener("paste", (event) => {
      const items = [...(event.clipboardData?.items ?? [])];
      const files = items
        .filter((item) => item.kind === "file" && item.type.startsWith("image/"))
        .map((item) => item.getAsFile())
        .filter(Boolean);
      if (!files.length) return;
      event.preventDefault();
      void this.#addImages(files);
    });

    this.element.querySelector("#engine-button").addEventListener("click", () => {
      void this.#openEngineMenu();
    });

    this.element.querySelector("#effort-button").addEventListener("click", () => {
      void this.#openEffortMenu();
    });

    dom.source.addEventListener("input", () => this.#refresh());

    this.element.querySelector("#clear").addEventListener("click", () => {
      dom.source.value = "";
      this.#setOutput([]);
      this.#refresh();
      dom.source.focus();
    });

    this.element.querySelector("#paste").addEventListener("click", async () => {
      // 剪贴板里是图就贴图，是文字就贴文字。
      // read_clipboard_image 给的是**原始 RGBA 像素**，不是 PNG，
      // 直接当 data URL 用会花屏——必须过一遍 pixelsToFile 编码。
      try {
        if (await invoke("clipboard_has_image")) {
          const shot = await invoke("read_clipboard_image");
          const file = await pixelsToFile(shot, `pasted-${Date.now()}.png`);
          if (file) {
            await this.#addImages([file]);
            return;
          }
        }
        dom.source.value = await invoke("read_clipboard_text");
      } catch {
        // 拿不到就聚焦输入框，让用户自己按 Ctrl+V。
      }
      this.#refresh();
      dom.source.focus();
    });

    this.element.querySelector("#swap").addEventListener("click", () => {
      if (this.#state.source === "auto") this.#state.source = "en";
      [this.#state.source, this.#state.target] = [this.#state.target, this.#state.source];
      this.#renderLabels();
    });

    dom.sourceLang.addEventListener("click", () => {
      this.#menu(dom.sourceLang, LANGUAGES, this.#state.source, (code) => {
        if (code === this.#state.target) {
          this.#state.target = this.#state.source === "auto" ? "zh-CN" : this.#state.source;
        }
        this.#state.source = code;
        this.#renderLabels();
      });
    });

    dom.targetLang.addEventListener("click", () => {
      this.#menu(
        dom.targetLang,
        LANGUAGES.filter((item) => item.code !== "auto"),
        this.#state.target,
        (code) => {
          if (code === this.#state.source) this.#state.source = "auto";
          this.#state.target = code;
          this.#renderLabels();
        },
      );
    });

    dom.domain.addEventListener("click", () => {
      this.#menu(dom.domain, DOMAINS, this.#state.domain, (code) => {
        this.#state.domain = code;
        this.#renderLabels();
      });
    });

    this.element.querySelector("#terms").addEventListener("click", () => {
      const entries = terms.entries();
      this.#menu(
        this.element.querySelector("#terms"),
        [
          {
            code: "__info",
            label: entries.length ? `已定义 ${entries.length} 条术语` : "还没有术语",
          },
          { code: "__edit", label: "编辑术语表…" },
          ...(entries.length ? [{ code: "__clear", label: "清空术语表" }] : []),
        ],
        null,
        (code) => {
          if (code === "__edit") this.#openTerms();
          if (code === "__clear") terms.clear();
        },
        (item) => item.code.startsWith("__info"),
      );
    });

    this.element.querySelector("#copy").addEventListener("click", () =>
      void copyText(dom.output.innerText),
    );

    // WebView2 的 speechSynthesis 在这台机器上 getVoices() 是空的，
    // 所以朗读走 Rust 侧的 SAPI（用系统语音包）。
    this.element.querySelector("#speak").addEventListener("click", () => {
      const text = dom.output.innerText.trim();
      if (!text) return;
      void invoke("speak_text", { text, lang: this.#state.target }).catch((error) =>
        console.error("朗读失败:", error),
      );
    });

    this.element.querySelector("#redo").addEventListener("click", () => void this.#translate());
    dom.go.addEventListener("click", () => void this.#translate());

    // 原文框里 Enter 直接翻译，Shift+Enter 才是换行。
    // isComposing 必须挡掉：中文输入法选词时的回车不能当成提交。
    dom.source.addEventListener("keydown", (event) => {
      if (event.key !== "Enter" || event.shiftKey || event.ctrlKey) return;
      if (event.isComposing || event.keyCode === 229) return;
      event.preventDefault();
      void this.#translate();
    });

    // Ctrl+Enter 仍然可用，给习惯旧键位的人留一条路。
    document.addEventListener("keydown", (event) => {
      if (!this.isOpen) return;
      if (event.ctrlKey && event.key === "Enter") {
        event.preventDefault();
        void this.#translate();
      }
    });
  }

  get isOpen() {
    return !this.element.hidden;
  }

  /// 下拉菜单。`disabledOf` 用来把纯提示项变灰。
  #menu(button, list, current, onPick, disabledOf = (item) => item.code.startsWith("__")) {
    const rect = button.getBoundingClientRect();
    showContextMenu(
      rect.left,
      rect.bottom + 4,
      list.map((item) => ({
        label: item.label,
        checked: current !== null && item.code === current,
        disabled: disabledOf(item),
        action: () => onPick(item.code),
      })),
    );
  }

  #renderLabels() {
    const dom = this.#dom;
    dom.sourceLang.innerHTML = `<strong>${labelOf(LANGUAGES, this.#state.source)}</strong> ▾`;
    dom.sourceLang.classList.toggle("is-auto", this.#state.source === "auto");
    dom.targetLang.innerHTML = `<strong>${labelOf(LANGUAGES, this.#state.target)}</strong> ▾`;
    dom.domain.textContent = `领域：${labelOf(DOMAINS, this.#state.domain)}`;
  }

  #refresh() {
    this.#dom.count.textContent = `${this.#dom.source.value.length} 字`;
    const hasInput = Boolean(this.#dom.source.value.trim()) || this.#images.length > 0;
    this.#dom.go.disabled = this.#state.translating || !hasInput;
  }

  #setOutput(segments, phonetic = null) {
    const dom = this.#dom;
    dom.output.replaceChildren();
    if (!segments.length) {
      const empty = document.createElement("span");
      empty.className = "is-empty";
      empty.textContent = "译文会出现在这里…";
      dom.output.append(empty);
      dom.copy.disabled = true;
      dom.speak.disabled = true;
      dom.redo.disabled = true;
      return;
    }
    for (const text of segments) {
      const line = document.createElement("div");
      line.className = "seg";
      line.textContent = text;
      dom.output.append(line);
    }
    // 单词级翻译才有音标，整句时后端不给。
    if (phonetic) {
      const badge = document.createElement("div");
      badge.className = "phonetic";
      badge.textContent = phonetic;
      dom.output.append(badge);
    }
    dom.copy.disabled = false;
    dom.speak.disabled = false;
    dom.redo.disabled = false;
  }

  async #translate() {
    const text = this.#dom.source.value.trim();
    // 只有图片、没有文字也能翻。
    if ((!text && this.#images.length === 0) || this.#state.translating) return;

    const dom = this.#dom;
    this.#state.translating = true;
    dom.go.disabled = true;
    dom.go.textContent = "翻译中…";
    const started = performance.now();

    try {
      const target = resolveDirection(text, this.#state.source, this.#state.target);
      const result = await invoke("translate_text", {
        text,
        source: this.#state.source,
        target,
        domain: this.#state.domain,
        terms: terms
          .entries()
          .map((item) => `${item.source} = ${item.target}`)
          .join("\n"),
        images: this.#images.map((item) => item.data),
      });
      const body = typeof result === "string" ? result : result?.text ?? "";
      const phonetic = typeof result === "string" ? null : result?.phonetic ?? null;
      this.#setOutput(String(body).split(/\n{2,}/).filter(Boolean), phonetic);
      // 自动检测时把实际方向写出来，免得用户以为翻错了。
      const arrow =
        this.#state.source === "auto"
          ? `${detectScript(text) === "zh" ? "中" : "英"} → ${target.startsWith("zh") ? "中" : "英"} · `
          : "";
      dom.latency.textContent = `${arrow}${Math.round(performance.now() - started)} ms`;
    } catch (error) {
      this.#setOutput([`翻译失败：${error}`], null);
    } finally {
      this.#state.translating = false;
      dom.go.innerHTML = "翻译 <kbd>↵</kbd>";
      this.#refresh();
    }
  }

  #openTerms() {
    const overlay = document.createElement("div");
    overlay.className = "terms-overlay";
    overlay.innerHTML = `
      <div class="terms-dialog" role="dialog" aria-label="术语表">
        <h3>术语表</h3>
        <p>一行一条，写成 <code>原文 = 译文</code>。翻译时会按这里的固定译法走。</p>
        <textarea class="terms-input" spellcheck="false" placeholder="prompt = 提示词&#10;token = 令牌"></textarea>
        <div class="terms-actions">
          <button class="chip" data-act="cancel">取消</button>
          <button class="primary" data-act="save">保存</button>
        </div>
      </div>
    `;
    const area = overlay.querySelector(".terms-input");
    area.value = terms.raw();

    const close = () => overlay.remove();
    overlay.addEventListener("click", (event) => {
      if (event.target === overlay) close();
    });
    overlay.querySelector('[data-act="cancel"]').addEventListener("click", close);
    overlay.querySelector('[data-act="save"]').addEventListener("click", () => {
      terms.save(area.value.trim());
      close();
    });
    // 这里的 ESC 只关弹窗，不能冒泡到 ViewManager 把整个视图也关掉。
    overlay.addEventListener("keydown", (event) => {
      if (event.key === "Escape") {
        event.stopPropagation();
        event.preventDefault();
        close();
      }
    });

    this.element.append(overlay);
    area.focus();
  }
}

export function initTranslate(manager) {
  return new TranslateView({
    name: "translate",
    manager,
    element: document.querySelector("#translate-view"),
    toggleButton: document.querySelector("#translate-button"),
    // 关掉这个视图后光标回到对话输入框，而不是停在「译」按钮上。
    returnFocus: document.querySelector("#message-input"),
    initialFocus: null,
  });
}
