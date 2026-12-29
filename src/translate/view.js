import "./translate.css";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { PanelView } from "../app/views";
import { copyText } from "../ui/clipboard";
import { showContextMenu } from "../ui/context-menu";
// 剪贴板图片是原始 RGBA，得用它转成 PNG。
import { pixelsToFile } from "../chat/screenshot";
import { formatTime } from "../ui/format";
import { DOMAINS, LANGUAGES, detectScript, labelOf, resolveDirection } from "./languages";

export class TranslateView extends PanelView {
  #state = { source: "auto", target: "auto", domain: "general", translating: false };
  #dom = {};
  /// 待翻译的图片，存 data URL。一次最多 4 张，再多模型也吃不下。
  #images = [];
  #engineConfig = null;
  #speech = null;
  #speakingButton = null;
  /// 主译文（供「复制」只复制第一条输出，不带音标/备选/说明）。
  #primaryText = "";
  onOpenHistory = null;

  constructor(options) {
    super(options);
    this.#render();
    this.#bind();
  }

  /// 每次切进来把光标放到原文里——这个界面的主操作就是往里粘东西。
  activate() {
    super.activate();
    this.focusSource();
    this.#refresh();
    void this.#loadEngine();
  }

  /// 窗口刚从托盘显示时 WebView 还没拿到系统焦点，短延时补几次聚焦。
  focusSource() {
    this.#dom.source.focus();
    for (const delay of [40, 120, 300]) {
      window.setTimeout(() => this.#dom.source.focus(), delay);
    }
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
      Array.isArray(row.alternatives) ? row.alternatives : [],
      row.notes ?? null,
    );
  }

  /// 划词翻译：填进原文框并立刻翻译，覆盖上一次的输入（含图片）。
  async quickTranslateText(text) {
    const trimmed = String(text ?? "").trim();
    if (!trimmed) return;
    // 内容一样就是同一个词被重复选中，不需要再翻一次；不一样才翻。
    const same = this.#dom.source.value.trim() === trimmed && this.#images.length === 0;
    this.#dom.source.value = trimmed;
    this.#images = [];
    this.#renderAttachments();
    this.#refresh();
    if (same) return;
    await this.#translate();
  }

  /// 截图翻译：清空原文框，把截到的图放进去并立刻翻译。
  async quickTranslateImage(file) {
    if (!file) return;
    this.#dom.source.value = "";
    this.#images = [];
    await this.#addImages([file]);
    this.#refresh();
    await this.#translate();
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

  /// 模型菜单。翻译的模型是独立配置，和聊天室互不影响。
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
    // 豆包那条暂时关掉了（要走上传 + attachment_block，链路太长），
    // 菜单里先不列，等接回来再放回第一项。
    const entries = [];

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

  #speechCtx = null;
  #speechGeneration = 0;

  #stopSpeaking() {
    this.#speechGeneration += 1;
    const speech = this.#speech;
    this.#speech = null;
    if (speech) {
      for (const source of speech.sources) {
        try {
          source.stop();
        } catch {}
      }
      speech.sources.clear();
      speech.cleanup?.();
      if (speech.streamId) void invoke("stop_speech", { streamId: speech.streamId }).catch(() => {});
    }
    this.#speakingButton?.classList.remove("is-speaking");
    this.#speakingButton = null;
  }

  async #speak(text, button) {
    const content = text.trim();
    if (!content) return;
    const same = this.#speakingButton === button;
    this.#stopSpeaking();
    if (same) return;
    button.classList.add("is-speaking");
    this.#speakingButton = button;
    const generation = this.#speechGeneration;
    const speech = { streamId: null, sources: new Set(), nextStart: 0, pending: [], pendingDecodes: 0, finished: false };
    this.#speech = speech;
    try {
      let ctx = this.#speechCtx;
      if (!ctx) {
        ctx = new (window.AudioContext || window.webkitAudioContext)();
        this.#speechCtx = ctx;
      }
      if (ctx.state === "suspended") void ctx.resume().catch(() => {});
      const unlisten = [];
      const settle = () => {
        if (this.#speech !== speech || !speech.finished) return;
        if (speech.sources.size > 0 || speech.pendingDecodes > 0) return;
        this.#speech = null;
        this.#speakingButton?.classList.remove("is-speaking");
        this.#speakingButton = null;
      };
      const finish = (engine) => {
        if (this.#speech !== speech || speech.finished) return;
        if (engine === "sapi") {
          this.#stopSpeaking();
          return;
        }
        speech.finished = true;
        settle();
      };
      const cleanup = () => {
        for (const off of unlisten) {
          try {
            off();
          } catch {}
        }
        speech.cleanup = null;
      };
      const fail = (error) => {
        console.error("朗读失败:", error);
        cleanup();
        if (this.#speech === speech) this.#stopSpeaking();
      };
      const pending = [];
      const onFrame = async (payload) => {
        if (this.#speech !== speech || generation !== this.#speechGeneration) return;
        if (payload?.streamId !== speech.streamId) {
          pending.push(payload);
          return;
        }
        speech.pendingDecodes += 1;
        try {
          const binary = atob(payload.data ?? "");
          const bytes = new Uint8Array(binary.length);
          for (let i = 0; i < binary.length; i += 1) bytes[i] = binary.charCodeAt(i);
          const buffer = await ctx.decodeAudioData(bytes.buffer);
          if (this.#speech !== speech || generation !== this.#speechGeneration) return;
          const source = ctx.createBufferSource();
          source.buffer = buffer;
          source.connect(ctx.destination);
          source.addEventListener("ended", () => {
            speech.sources.delete(source);
            settle();
          });
          const startAt = Math.max(ctx.currentTime, speech.nextStart);
          source.start(startAt);
          speech.nextStart = startAt + buffer.duration;
          speech.sources.add(source);
        } catch (error) {
          fail(error);
        } finally {
          speech.pendingDecodes -= 1;
          settle();
        }
      };
      speech.cleanup = cleanup;
      unlisten.push(
        await listen("tts://frame", (event) => void onFrame(event.payload)),
        await listen("tts://done", (event) => {
          if (event.payload?.streamId !== speech.streamId) return;
          finish(event.payload?.engine);
          cleanup();
        }),
        await listen("tts://error", (event) => {
          if (event.payload?.streamId !== speech.streamId) return;
          fail(event.payload?.message ?? "朗读失败");
          cleanup();
        }),
      );
      const streamId = await invoke("speak_text", { text: content });
      if (this.#speech !== speech || generation !== this.#speechGeneration) {
        void invoke("stop_speech", { streamId }).catch(() => {});
        return;
      }
      speech.streamId = streamId;
      for (const payload of pending.splice(0)) void onFrame(payload);
    } catch (error) {
      fail(error);
    }
  }

  #speakButton(text) {
    const button = document.createElement("button");
    button.type = "button";
    button.className = "speak-button";
    button.title = `朗读：${text}`;
    button.setAttribute("aria-label", "朗读");
    button.innerHTML =
      '<svg viewBox="0 0 24 24" aria-hidden="true" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="M11 5 6 9H3v6h3l5 4V5Z" /><path d="M15.5 8.5a5 5 0 0 1 0 7" /><path d="M18.5 5.5a9 9 0 0 1 0 13" /></svg>';
    button.addEventListener("click", () => void this.#speak(text, button));
    return button;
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
          <button class="lang-swap" id="swap" aria-label="交换源语言和目标语言" title="交换语言">⇄</button>
          <button class="lang-button is-auto" id="target-lang"><strong>自动检测</strong> ▾</button>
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
            <textarea class="source" id="tr-source" aria-label="要翻译的内容" placeholder="粘贴或输入要翻译的内容…"></textarea>
            <div class="attachments" id="attachments" hidden></div>
          </div>
          <div class="pane-foot">
            <span id="count">0 字</span>
            <span>选中文字后双击 Ctrl 自动填入并翻译 · Enter 翻译 · Shift+Enter 换行</span>
          </div>
        </section>

        <section class="pane">
          <div class="pane-head">
            <strong>译文</strong>
            <div class="pane-tools">
              <button class="chip" id="copy" disabled>复制</button>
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
      [this.#state.source, this.#state.target] = [this.#state.target, this.#state.source];
      this.#renderLabels();
    });

    dom.sourceLang.addEventListener("click", () => {
      this.#menu(dom.sourceLang, LANGUAGES, this.#state.source, (code) => {
        this.#state.source = code;
        this.#renderLabels();
      });
    });

    dom.targetLang.addEventListener("click", () => {
      this.#menu(dom.targetLang, LANGUAGES, this.#state.target, (code) => {
        this.#state.target = code;
        this.#renderLabels();
      });
    });

    dom.domain.addEventListener("click", () => {
      this.#menu(dom.domain, DOMAINS, this.#state.domain, (code) => {
        this.#state.domain = code;
        this.#renderLabels();
      });
    });

    this.element.querySelector("#copy").addEventListener("click", () =>
      void copyText(this.#primaryText),
    );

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

  #setOutput(segments, phonetic = null, alternatives = [], notes = null) {
    const dom = this.#dom;
    this.#stopSpeaking();
    dom.output.replaceChildren();
    this.#primaryText = segments[0] ?? "";
    if (!segments.length) {
      const empty = document.createElement("span");
      empty.className = "is-empty";
      empty.textContent = "译文会出现在这里…";
      dom.output.append(empty);
      dom.copy.disabled = true;
      dom.redo.disabled = true;
      return;
    }
    for (const text of segments) {
      const line = document.createElement("div");
      line.className = "seg";
      const copy = document.createElement("span");
      copy.className = "seg-text";
      copy.textContent = text;
      line.append(copy, this.#speakButton(text));
      dom.output.append(line);
    }
    // 单词级翻译才有音标，整句时后端不给。
    if (phonetic) {
      const badge = document.createElement("div");
      badge.className = "phonetic";
      badge.textContent = phonetic;
      dom.output.append(badge);
    }
    if (alternatives.length) {
      const block = document.createElement("details");
      block.className = "alternatives";
      block.open = true;
      const summary = document.createElement("summary");
      summary.textContent = `备选译法（${alternatives.length}）`;
      block.append(summary);
      for (const text of alternatives) {
        const item = document.createElement("div");
        item.className = "alternative";
        const copy = document.createElement("span");
        copy.className = "seg-text";
        copy.textContent = text;
        item.append(copy, this.#speakButton(text));
        block.append(item);
      }
      dom.output.append(block);
    }
    if (notes) {
      const note = document.createElement("div");
      note.className = "translate-notes";
      note.textContent = `说明：${notes}`;
      dom.output.append(note);
    }
    dom.copy.disabled = false;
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
      const target = resolveDirection(text, this.#state.target);
      const result = await invoke("translate_text", {
        text,
        source: this.#state.source,
        target,
        domain: this.#state.domain,
        images: this.#images.map((item) => item.data),
      });
      const body = typeof result === "string" ? result : result?.text ?? "";
      const phonetic = typeof result === "string" ? null : result?.phonetic ?? null;
      const alternatives = typeof result === "string" ? [] : result?.alternatives ?? [];
      const notes = typeof result === "string" ? null : result?.notes ?? null;
      this.#setOutput(String(body).split(/\n{2,}/).filter(Boolean), phonetic, alternatives, notes);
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
