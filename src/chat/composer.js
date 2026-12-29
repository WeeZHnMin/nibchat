import { invoke } from "@tauri-apps/api/core";
import { closeContextMenu, showContextMenu } from "../ui/context-menu";
import { REASONING_LEVELS, reasoningLabel } from "../settings/model-settings";
import { showImagePreview } from "../render/media";
import { open as openDialog } from "@tauri-apps/plugin-dialog";
import { captureScreenshot, pixelsToFile } from "./screenshot";
import { buildAttachmentPart } from "./attachments";
import { copyText } from "../ui/clipboard";
import { formatFileSize } from "../ui/format";
import {
  currentWorkEfforts,
  currentWorkModel,
  currentWorkQuota,
  currentWorkSelection,
  displayWorkModelName,
  loadWorkModels,
  refreshWorkQuota,
  setWorkEffort,
  setWorkModel,
} from "./work-selection";

function formatCount(value) {
  if (value >= 10000) return `${Math.round(value / 1000)}k`;
  if (value >= 1000) return `${(value / 1000).toFixed(1)}k`;
  return String(value);
}

export function initComposer({
  appendMessage,
  onStop,
  onReasoningChange,
  onModelChange,
  onListModels,
  onProviderChange,
  onCatchUpPreview,
}) {
  const input = document.querySelector("#message-input");
  const picker = document.querySelector("#attachment-input");
  const folderPicker = document.querySelector("#folder-input");
  const attachButton = document.querySelector("#add-attachment");
  const stopButton = document.querySelector("#stop-generation");
  const thinkingToggle = document.querySelector("#thinking-toggle");
  const quotaEl = document.querySelector("#work-quota");
  const list = document.querySelector("#attachment-list");
  const composer = document.querySelector("#composer");
  const resizeHandle = document.querySelector("#composer-resize");
  const toolbar = composer.querySelector(".composer-toolbar");
  const previewUrls = new Map();
  const sentTexts = [];
  let selectedFiles = [];

  let selectedFolder = null;
  let historyIndex = -1;
  let draft = "";
  const HEIGHT_KEY = "nibchat.composer-height";
  const MIN_COMPOSER_HEIGHT = 100;
  let manualHeight = loadManualHeight();

  function loadManualHeight() {
    try {
      const value = Number(localStorage.getItem(HEIGHT_KEY));
      return Number.isFinite(value) && value > 0 ? value : null;
    } catch {
      return null;
    }
  }

  function saveManualHeight(value) {
    if (value == null) localStorage.removeItem(HEIGHT_KEY);
    else localStorage.setItem(HEIGHT_KEY, String(Math.round(value)));
  }

  function composerLimits() {
    const maxComposer = Math.max(160, Math.min(260, Math.round(window.innerHeight * 0.45)));
    const style = getComputedStyle(composer);
    const vertical =
      parseFloat(style.paddingTop) +
      parseFloat(style.paddingBottom) +
      parseFloat(style.borderTopWidth) +
      parseFloat(style.borderBottomWidth);
    const attachments = list.hidden
      ? 0
      : list.offsetHeight + parseFloat(getComputedStyle(list).marginBottom || "0");
    const chrome = vertical + (toolbar.offsetHeight || 30) + attachments;
    return { chrome, maxComposer, maxInput: Math.max(38, maxComposer - chrome) };
  }

  function naturalInputHeight() {
    input.style.height = "auto";
    return Math.max(38, input.scrollHeight);
  }

  function autosize() {
    const limits = composerLimits();
    const needed = Math.min(naturalInputHeight(), limits.maxInput);
    const pinned =
      manualHeight == null ? 0 : Math.max(0, Math.min(manualHeight - limits.chrome, limits.maxInput));
    input.style.height = `${Math.max(needed, pinned)}px`;
  }

  let drag = null;

  resizeHandle.addEventListener("pointerdown", (event) => {
    if (event.button !== 0) return;
    event.preventDefault();
    drag = { pointerId: event.pointerId, startY: event.clientY, startHeight: composer.offsetHeight };
    try {
      resizeHandle.setPointerCapture(event.pointerId);
    } catch {}
    composer.classList.add("is-resizing");
    document.body.classList.add("is-resizing-composer");
  });

  resizeHandle.addEventListener("pointermove", (event) => {
    if (!drag || event.pointerId !== drag.pointerId) return;
    const limits = composerLimits();
    const needed = Math.min(naturalInputHeight(), limits.maxInput);
    const minComposer = Math.max(MIN_COMPOSER_HEIGHT, limits.chrome + needed);
    const target = drag.startHeight + (drag.startY - event.clientY);
    const height = Math.min(Math.max(target, minComposer), limits.maxComposer);
    input.style.height = `${Math.max(38, height - limits.chrome)}px`;
  });

  function finishDrag(event) {
    if (!drag || (event && event.pointerId !== drag.pointerId)) return;
    const pointerId = drag.pointerId;
    drag = null;
    try {
      if (resizeHandle.hasPointerCapture?.(pointerId)) resizeHandle.releasePointerCapture(pointerId);
    } catch {}
    composer.classList.remove("is-resizing");
    document.body.classList.remove("is-resizing-composer");
    manualHeight = composer.offsetHeight;
    saveManualHeight(manualHeight);
    autosize();
  }

  resizeHandle.addEventListener("pointerup", finishDrag);
  resizeHandle.addEventListener("pointercancel", finishDrag);

  resizeHandle.addEventListener("dblclick", () => {
    manualHeight = null;
    saveManualHeight(null);
    autosize();
  });

  window.addEventListener("resize", autosize);
  input.addEventListener("input", autosize);

  const observer = new ResizeObserver(() => {
    // 写成 CSS 变量而不是内联 padding-bottom：空对话时 CSS 的 :has() 规则要把这块
    // 收窄好让品牌字标居中，内联样式会盖掉它。
    document
      .querySelector("#conversation")
      .style.setProperty("--composer-pad", `${composer.offsetHeight + 24}px`);
  });
  observer.observe(composer);

  const FILE_KINDS = [
    { test: /^(pdf)$/i, kind: "PDF", tone: "pdf" },
    { test: /^(xlsx?|csv|ods)$/i, kind: "Excel", tone: "sheet" },
    { test: /^(docx?|odt|rtf)$/i, kind: "Word", tone: "doc" },
    { test: /^(pptx?|odp)$/i, kind: "PPT", tone: "slide" },
    { test: /^(zip|rar|7z|gz|tar)$/i, kind: "压缩包", tone: "archive" },
    { test: /^(png|jpe?g|gif|webp|bmp|svg)$/i, kind: "图片", tone: "image" },
    { test: /^(mp4|mov|avi|mkv|webm)$/i, kind: "视频", tone: "video" },
    { test: /^(mp3|wav|flac|m4a|ogg)$/i, kind: "音频", tone: "audio" },
    { test: /^(txt|md|log)$/i, kind: "文本", tone: "text" },
    { test: /^(cmd|bat|ps1|sh)$/i, kind: "脚本", tone: "script" },
  ];

  const CODE_EXT = /^(js|mjs|cjs|ts|tsx|jsx|py|rs|go|java|kt|c|h|cpp|hpp|cs|php|rb|lua|sql|json|ya?ml|toml|xml|html|css)$/i;

  function describeFile(file) {
    const extension = (file.name.split(".").pop() || "").toLowerCase();
    const entry =
      FILE_KINDS.find((item) => item.test.test(extension)) ??
      (CODE_EXT.test(extension)
        ? { kind: "代码", tone: "code" }
        : { kind: extension ? extension.toUpperCase() : "文件", tone: "plain" });
    const badge = document.createElement("span");
    badge.className = `attachment-badge attachment-badge--${entry.tone}`;
    badge.setAttribute("aria-hidden", "true");
    badge.textContent = extension.slice(0, 4).toUpperCase() || "?";
    return { badge, kind: entry.kind };
  }

  function renderAttachments() {
    for (const url of previewUrls.values()) URL.revokeObjectURL(url);
    previewUrls.clear();
    list.replaceChildren();
    const hasAny = selectedFiles.length > 0 || Boolean(selectedFolder);
    list.hidden = !hasAny;
    composer.classList.toggle("has-attachments", hasAny);

    if (selectedFolder) {
      const { name, path } = selectedFolder;
      const chip = document.createElement("span");
      chip.className = "attachment-chip attachment-chip--folder";
      const badge = document.createElement("span");
      badge.className = "attachment-badge attachment-badge--folder";
      badge.textContent = "📁";
      badge.setAttribute("aria-hidden", "true");
      const meta = document.createElement("span");
      meta.className = "attachment-meta";
      const title = document.createElement("span");
      title.className = "attachment-name";
      title.textContent = name;
      const sub = document.createElement("span");
      sub.className = "attachment-sub";
      sub.textContent = path;
      meta.append(title, sub);
      const remove = document.createElement("button");
      remove.type = "button";
      remove.setAttribute("aria-label", `移除文件夹 ${name}`);
      remove.textContent = "×";
      remove.addEventListener("click", () => {
        selectedFolder = null;
        renderAttachments();
      });
      chip.append(badge, meta, remove);
      list.append(chip);
    }

    for (const [index, file] of selectedFiles.entries()) {
      const chip = document.createElement("span");
      const isImage = file.type.startsWith("image/");
      chip.className = isImage ? "attachment-chip attachment-chip--image" : "attachment-chip";

      if (isImage) {
        const thumb = document.createElement("img");
        const url = URL.createObjectURL(file);
        previewUrls.set(file, url);
        thumb.src = url;
        thumb.alt = file.name;
        thumb.title = file.name;
        thumb.addEventListener("click", () => showImagePreview(url, file.name, file.name));
        chip.append(thumb);
      } else {
        const { badge, kind } = describeFile(file);
        chip.classList.add("attachment-chip--file");
        chip.append(badge);
        const meta = document.createElement("span");
        meta.className = "attachment-meta";
        const name = document.createElement("span");
        name.className = "attachment-name";
        name.textContent = file.name;
        name.title = file.name;
        const sub = document.createElement("span");
        sub.className = "attachment-sub";
        sub.textContent = [kind, formatFileSize(file.size)].filter(Boolean).join(" · ");
        meta.append(name, sub);
        chip.append(meta);
      }

      const remove = document.createElement("button");
      remove.type = "button";
      remove.setAttribute("aria-label", `移除 ${file.name}`);
      remove.textContent = "×";
      remove.addEventListener("click", () => {
        selectedFiles.splice(index, 1);
        renderAttachments();
      });
      chip.append(remove);
      list.append(chip);
    }
    autosize();
  }

  function reset() {
    selectedFiles = [];
    picker.value = "";
    input.value = "";
    historyIndex = -1;
    draft = "";
    renderAttachments();
    autosize();
  }

  function clearText() {
    input.value = "";
    historyIndex = -1;
    draft = "";
    autosize();
  }

  function recall(index) {
    historyIndex = index;
    input.value = index >= sentTexts.length ? draft : sentTexts[index];
    input.setSelectionRange(input.value.length, input.value.length);
    autosize();
  }

  function caretOnFirstVisualLine() {
    if (input.selectionStart !== input.selectionEnd) return false;
    if (input.selectionStart === 0) return true;
    const style = getComputedStyle(input);
    const mirror = document.createElement("div");
    mirror.style.position = "absolute";
    mirror.style.visibility = "hidden";
    mirror.style.whiteSpace = "pre-wrap";
    mirror.style.wordBreak = "break-word";
    mirror.style.overflowWrap = "break-word";
    mirror.style.boxSizing = "content-box";
    mirror.style.font = style.font;
    mirror.style.fontFamily = style.fontFamily;
    mirror.style.fontSize = style.fontSize;
    mirror.style.fontWeight = style.fontWeight;
    mirror.style.fontStyle = style.fontStyle;
    mirror.style.lineHeight = style.lineHeight;
    mirror.style.letterSpacing = style.letterSpacing;
    mirror.style.width = `${input.clientWidth - (parseFloat(style.paddingLeft) || 0) - (parseFloat(style.paddingRight) || 0)}px`;
    mirror.style.padding = "0";
    mirror.style.border = "0";
    mirror.textContent = input.value.slice(0, input.selectionStart);
    document.body.append(mirror);
    const height = mirror.getBoundingClientRect().height;
    mirror.remove();
    return height <= (parseFloat(style.lineHeight) || 19) + 1;
  }

  function navigateHistory(direction) {
    if (direction === -1) {
      if (!caretOnFirstVisualLine()) return false;
    } else {
      if (input.selectionStart !== input.value.length || input.selectionEnd !== input.value.length) return false;
      if (input.value.includes("\n")) return false;
    }
    if (historyIndex === -1) {
      if (direction === -1) {
        if (!sentTexts.length) return false;
        draft = input.value;
        recall(sentTexts.length - 1);
        return true;
      }
      return false;
    }
    if (direction === -1) {
      if (historyIndex === 0) return true;
      recall(historyIndex - 1);
      return true;
    }
    recall(historyIndex + 1);
    return true;
  }

  async function buildParts(text, files) {
    const parts = [];
    if (text) parts.push({ type: "text", text });
    for (const file of files) {
      parts.push(await buildAttachmentPart(file));
    }
    return parts;
  }

  async function buildFolderPart({ name, path }) {
    try {
      const saved = await invoke("import_folder", { path });
      return {
        type: "folder",
        name: saved.path?.split("/").pop() || name,
        path: saved.path,
        tree: saved.tree,
        fileCount: saved.fileCount,
        truncated: saved.total ?? null,
      };
    } catch (error) {
      console.error("[文件夹] 导入失败:", error);
      return { type: "folder", name, uploadError: String(error) };
    }
  }

  async function send({ interrupt = false } = {}) {
    const text = input.value.trim();
    const files = [...selectedFiles];
    const folder = selectedFolder;
    if (!text && !files.length && !folder) return;

    historyIndex = -1;
    draft = "";
    if (text) {
      sentTexts.push(text);
      if (sentTexts.length > 100) sentTexts.shift();
    }

    selectedFiles = [];
    selectedFolder = null;
    picker.value = "";
    input.value = "";
    renderAttachments();

    let parts;
    try {
      parts = await buildParts(text, files);
      if (folder) {
        const folderPart = await buildFolderPart(folder);
        if (folderPart) parts.push(folderPart);
      }
    } catch (error) {
      console.error("[send] 构建消息失败:", error);
      return;
    }
    const message = { role: "user", parts };
    const busy = composer.classList.contains("is-busy");
    const rendered = appendMessage(message, { pending: busy });
    window.dispatchEvent(
      new CustomEvent("nibchat:send", { detail: { text, files, message, rendered } }),
    );
    input.focus();
    return rendered;
  }

  function addFiles(files) {
    if (!files?.length) return;
    selectedFiles.push(...files);
    renderAttachments();
    input.focus();
  }

  /// 截图只实现了 Windows。不支持时把入口藏起来，而不是让人点了报错。
  let captureSupported = null;
  let captureExcludeMain = null;
  async function loadCaptureConfig() {
    if (captureSupported !== null) return;
    try {
      const config = await invoke("get_capture_config");
      captureSupported = Boolean(config?.supported);
      captureExcludeMain = Boolean(config?.excludeMain);
    } catch {
      captureSupported = false;
      captureExcludeMain = true;
    }
  }

  async function setCaptureExcludeMain(value) {
    captureExcludeMain = value;
    try {
      await invoke("set_capture_config", { config: { excludeMain: value } });
    } catch (error) {
      console.error("[截图] 保存设置失败:", error);
    }
  }

  async function takeScreenshot() {
    try {
      const file = await captureScreenshot();
      if (file) addFiles([file]);
    } catch {
    }
  }

  async function openMenu() {
    const rect = attachButton.getBoundingClientRect();
    attachButton.setAttribute("aria-expanded", "true");
    await loadCaptureConfig();
    const items = [
      {
        label: "上传文件或图片",
        action: () => {
          attachButton.setAttribute("aria-expanded", "false");
          picker.click();
        },
      },
      {
        label: "上传文件夹",
        action: () => {
          attachButton.setAttribute("aria-expanded", "false");
          void pickFolder();
        },
      },
    ];
    if (captureSupported) {
      items.push(
        { separator: true },
        {
          label: "截图",
          action: () => {
            attachButton.setAttribute("aria-expanded", "false");
            void takeScreenshot();
          },
          checkbox: true,
          checked: captureExcludeMain,
          checkboxLabel: "截图时排除 NibChat 窗口",
          onCheck: (next) => setCaptureExcludeMain(next),
        },
      );
    }
    showContextMenu(rect.left, rect.top - 8, items, { placement: "above" });
    window.addEventListener(
      "pointerdown",
      () => attachButton.setAttribute("aria-expanded", "false"),
      { once: true },
    );
  }

  attachButton.addEventListener("click", () => {
    if (attachButton.getAttribute("aria-expanded") === "true") {
      attachButton.setAttribute("aria-expanded", "false");
      closeContextMenu();
      return;
    }
    void openMenu();
  });
  picker.addEventListener("change", () => {
    addFiles(picker.files);
    picker.value = "";
  });

  async function pickFolder() {
    if (!window.__TAURI_INTERNALS__) {
      folderPicker.click();
      return;
    }
    try {
      const chosen = await openDialog({
        directory: true,
        multiple: false,
        title: "选择要上传的文件夹",
      });
      if (!chosen) return;
      const path = typeof chosen === "string" ? chosen : chosen.path;
      if (!path) return;
      const name = path.split(/[\/]/).filter(Boolean).pop() || "folder";
      selectedFolder = { name, path };
      renderAttachments();
      input.focus();
    } catch (error) {
      console.error("[文件夹] 选择失败:", error);
    }
  }
  input.addEventListener("input", (event) => {
    if (event.isComposing) return;
    if (historyIndex !== -1) {
      historyIndex = -1;
      draft = "";
    }
  });

  // WebView2 不给原生右键菜单，输入框里选不了「复制 / 粘贴」。
  // 这里补一个，和消息区那套一致。
  input.addEventListener("contextmenu", (event) => {
    event.preventDefault();

    async function paste() {
      // 不走 navigator.clipboard.readText()：它要求 document 有焦点，
      // 右键菜单弹出时未必满足，实测直接抛 NotAllowedError。
      const text = await invoke("read_clipboard_text").catch(() => "");
      if (!text) return;
      const start = input.selectionStart ?? input.value.length;
      const end = input.selectionEnd ?? start;
      input.setRangeText(text, start, end, "end");
      input.dispatchEvent(new Event("input", { bubbles: true }));
      input.focus();
    }

    const selected = input.value.slice(input.selectionStart ?? 0, input.selectionEnd ?? 0);
    const items = [];
    if (selected) {
      items.push({ label: "复制", action: () => void copyText(selected) });
    }
    items.push({ label: "粘贴", action: () => void paste() });
    if (input.value) {
      items.push({ label: "全选", action: () => input.select() });
      items.push({ label: "清空", action: () => setText("") });
    }

    showContextMenu(event.clientX, event.clientY, items);
  });

  input.addEventListener("paste", async (event) => {
    const items = [...(event.clipboardData?.items ?? [])];
    const files = items
      .filter((item) => item.kind === "file")
      .map((item) => item.getAsFile())
      .filter(Boolean);

    if (files.length) {
      event.preventDefault();
      addFiles(files.map((file, index) =>
        file.name && file.name !== "image.png"
          ? file
          : new File([file], `pasted-${Date.now()}-${index}.png`, { type: file.type || "image/png" }),
      ));
      return;
    }

    if (!window.__TAURI_INTERNALS__) return;

    const hasImage = await invoke("clipboard_has_image").catch(() => false);
    if (!hasImage) return;

    event.preventDefault();
    try {
      const shot = await invoke("read_clipboard_image");
      const file = await pixelsToFile(shot, `pasted-${Date.now()}.png`);
      if (file) addFiles([file]);
    } catch {}
  });
  input.addEventListener("keydown", (event) => {
    if (event.isComposing) return;
    if (event.key === "Enter" && !event.shiftKey) {
      event.preventDefault();
      void send();
      return;
    }
    if (event.key === "ArrowUp" || event.key === "ArrowDown") {
      if (event.altKey || event.ctrlKey || event.metaKey) return;
      const direction = event.key === "ArrowUp" ? -1 : 1;
      if (navigateHistory(direction)) event.preventDefault();
    }
  });
  function setText(value) {
    input.value = value;
    historyIndex = -1;
    draft = value;
    input.focus();
    input.setSelectionRange(value.length, value.length);
    autosize();
  }

  function setBusy(busy) {
    composer.classList.toggle("is-busy", busy);
    input.setAttribute("aria-busy", String(busy));
    input.placeholder = busy ? "继续输入，模型会在下一步看到…" : "发消息...";
    stopButton.hidden = !busy;
    if (!busy) input.focus();
  }

  stopButton.addEventListener("click", () => onStop?.());

  let effort = "off";
  let modelName = "";
  let loadingModels = false;
  let loadingWorkModels = false;

  let protocol = "openai";

  let doubaoMode = "fast";

  function shortModel(name) {
    if (name.length <= 18) return name;
    return `${name.slice(0, 9)}…${name.slice(-6)}`;
  }

  function renderWorkQuota() {
    if (!quotaEl) return;
    if (protocol !== "doubao_work") {
      quotaEl.hidden = true;
      return;
    }
    quotaEl.hidden = false;
    const quota = currentWorkQuota();
    quotaEl.classList.toggle("is-loading", quota.status === "loading" || quota.status === "idle");
    quotaEl.classList.toggle("is-error", quota.status === "error" && !quota.remaining);
    if (quota.remaining) {
      quotaEl.textContent = `可用额度 ${quota.remaining}`;
    } else if (quota.status === "error") {
      quotaEl.textContent = "可用额度 --";
    } else {
      quotaEl.textContent = "可用额度 …";
    }
    const lines = [];
    if (quota.remaining) lines.push(`可用额度：${quota.remaining}`);
    for (const item of quota.items) {
      const title = item.title || "额度";
      lines.push(`${title}：已用 ${item.used} / 共 ${item.total}`);
    }
    if (quota.error) lines.push(`刷新失败：${quota.error}`);
    lines.push("点击刷新");
    quotaEl.title = lines.join("\n");
  }

  function renderEffort() {
    renderWorkQuota();
    if (protocol === "doubao_work") {
      const choice = currentWorkSelection();
      const model = currentWorkModel();
      thinkingToggle.textContent = `☁ ${displayWorkModelName(model)} · ${choice.effortName || "自动"}`;
      thinkingToggle.setAttribute("aria-pressed", "false");
      thinkingToggle.setAttribute("aria-haspopup", "menu");
      thinkingToggle.setAttribute("aria-expanded", "false");
      thinkingToggle.title = `豆包云电脑：${choice.name} · 推理强度 ${choice.effortName}`;
      return;
    }
    if (protocol === "doubao") {
      thinkingToggle.textContent = doubaoMode === "expert" ? "豆包 · 专家" : "豆包 · 快速";
      thinkingToggle.setAttribute("aria-pressed", "false");
      thinkingToggle.setAttribute("aria-haspopup", "menu");
      thinkingToggle.setAttribute("aria-expanded", "false");
      thinkingToggle.title = "当前用豆包网页版对话；点这里可以切换模型或档位";
      return;
    }
    const label = modelName ? shortModel(modelName) : "选择模型";
    const suffix = effort === "off" ? "" : ` · ${reasoningLabel(effort)}`;
    thinkingToggle.textContent = `${label}${suffix}`;
    thinkingToggle.setAttribute("aria-pressed", String(effort !== "off"));
    thinkingToggle.setAttribute("aria-haspopup", "menu");
    thinkingToggle.setAttribute("aria-expanded", "false");
    thinkingToggle.title = modelName
      ? `模型 ${modelName}，推理强度 ${reasoningLabel(effort)}`
      : "选择模型和推理强度";
  }

  async function applyEffort(value) {
    if (value === effort) return;
    const previous = effort;
    effort = value;
    renderEffort();
    try {
      await onReasoningChange?.(value);
    } catch {
      effort = previous;
      renderEffort();
    }
  }

  async function applyModel(name) {
    if (!name) return;
    if (name === modelName && protocol === "openai") return;
    const previous = { modelName, protocol };
    modelName = name;
    protocol = "openai";
    renderEffort();
    try {
      await onModelChange?.(name);
      await onProviderChange?.({ protocol: "openai", mode: null });
    } catch {
      modelName = previous.modelName;
      protocol = previous.protocol;
      renderEffort();
    }
  }

  async function applyProvider(nextProtocol, nextMode, options = {}) {
    const remote = nextProtocol === "doubao"
      ? "doubao"
      : nextProtocol === "doubao_work"
        ? "doubao_work"
        : "openai";
    const next = {
      protocol: remote,
      mode: remote === "doubao" ? (nextMode === "expert" ? "expert" : "fast") : null,
    };
    const previous = { protocol, doubaoMode };
    if (
      next.protocol === protocol
      && (next.protocol !== "doubao" || next.mode === doubaoMode)
    ) {
      return;
    }
    protocol = next.protocol;
    if (next.protocol === "doubao") doubaoMode = next.mode;
    if (next.protocol === "doubao_work") {
      selectedFiles = [];
      selectedFolder = null;
      renderAttachments();
      void refreshWorkQuota().catch(() => {});
    }
    renderEffort();
    if (options.persist === false) return;
    try {
      await onProviderChange?.({
        protocol,
        mode: protocol === "doubao" ? doubaoMode : null,
      });
    } catch (error) {
      protocol = previous.protocol;
      doubaoMode = previous.doubaoMode;
      renderEffort();
      console.error("切换协议失败:", error);
    }
  }

  function setProvider(next) {
    protocol = next?.protocol === "doubao"
      ? "doubao"
      : next?.protocol === "doubao_work"
        ? "doubao_work"
        : "openai";
    doubaoMode = next?.mode === "expert" ? "expert" : "fast";
    renderEffort();
    if (protocol === "doubao_work") void refreshWorkQuota().catch(() => {});
  }

  function openEffortMenu() {
    const rect = thinkingToggle.getBoundingClientRect();
    thinkingToggle.setAttribute("aria-expanded", "true");
    showContextMenu(
      rect.left,
      rect.top - 8,
      [
        { label: `模型：${modelName || "未选择"}`, disabled: true },
        { separator: true },
        ...REASONING_LEVELS.map((level) => ({
          label:
            level.value === effort
              ? `✓ ${level.label} · ${level.hint}`
              : `${level.label} · ${level.hint}`,
          action: () => void applyEffort(level.value),
        })),
      ],
      { placement: "above" },
    );
    const reset = () => thinkingToggle.setAttribute("aria-expanded", "false");
    window.addEventListener("pointerdown", reset, { once: true });
  }

  function showWorkCard(items, { searchable = false } = {}) {
    const rect = thinkingToggle.getBoundingClientRect();
    thinkingToggle.setAttribute("aria-expanded", "true");
    showContextMenu(rect.left, rect.top - 8, items, {
      placement: "above",
      searchable,
    });
    const reset = () => thinkingToggle.setAttribute("aria-expanded", "false");
    window.addEventListener("pointerdown", reset, { once: true });
  }

  function openWorkEffortMenu() {
    const model = currentWorkModel();
    const choice = currentWorkSelection();
    const options = currentWorkEfforts();
    const mark = (active) => (active ? "✓ " : "");
    showWorkCard([
      { label: `模型：${choice.name}`, disabled: true },
      { separator: true },
      ...options.map((option) => ({
        label: `${mark(option.level === choice.effortLevel)}${option.name}`,
        action: () => {
          if (setWorkEffort(option.level)) renderEffort();
        },
      })),
    ]);
  }

  let workMenuSeq = 0;

  const isMenuOpen = () => thinkingToggle.getAttribute("aria-expanded") === "true";

  const switchAwayItem = () => ({
    label: "切换到 OpenAI / 豆包对话…",
    title: "回到通用模型菜单，可切回豆包快速、专家或 OpenAI 兼容模型",
    action: () => {
      workMenuSeq += 1;
      void openModelMenu();
    },
  });

  const workLoadingItems = () => [
    { label: "正在获取云电脑模型…", disabled: true },
    { separator: true },
    switchAwayItem(),
  ];

  async function openWorkModelMenu() {
    if (loadingWorkModels) {
      showWorkCard(workLoadingItems());
      return;
    }
    loadingWorkModels = true;
    const seq = ++workMenuSeq;
    showWorkCard(workLoadingItems());
    let list = [];
    try {
      list = await loadWorkModels({ force: true });
    } catch (error) {
      if (seq === workMenuSeq && protocol === "doubao_work" && isMenuOpen()) {
        showWorkCard([
          { label: `获取模型列表失败：${String(error).slice(0, 120)}`, disabled: true },
          { label: "重试", action: () => void openWorkModelMenu() },
          { separator: true },
          switchAwayItem(),
        ]);
      }
      return;
    } finally {
      loadingWorkModels = false;
    }
    if (seq !== workMenuSeq || protocol !== "doubao_work" || !isMenuOpen()) return;
    const active = currentWorkSelection();
    const mark = (selected) => (selected ? "✓ " : "");
    const items = [
      switchAwayItem(),
      { separator: true },
      ...list.map((model) => {
        const labelName = model.key === "9" ? "自动" : model.name;
        const tag = model.tag ? `  ${model.tag}` : "";
        return {
          label: `${mark(active.key === model.key)}${labelName}${tag}`,
          title: `${model.name}${model.tag ? ` · ${model.tag}` : ""}`,
          action: () => {
            if (!setWorkModel(model.key)) return;
            renderEffort();
            openWorkEffortMenu();
          },
        };
      }),
      { separator: true },
      {
        label: `推理强度：${active.effortName} ›`,
        title: `当前模型：${active.name}`,
        action: () => openWorkEffortMenu(),
      },
    ];
    showWorkCard(items, { searchable: list.length > 8 });
  }

  async function openModelMenu() {
    const rect = thinkingToggle.getBoundingClientRect();
    if (loadingModels) {
      thinkingToggle.setAttribute("aria-expanded", "true");
      showContextMenu(rect.left, rect.top - 8, [{ label: "正在获取模型…", disabled: true }], {
        placement: "above",
      });
      return;
    }
    thinkingToggle.setAttribute("aria-expanded", "true");
    loadingModels = true;
    showContextMenu(rect.left, rect.top - 8, [{ label: "正在获取模型…", disabled: true }], {
      placement: "above",
    });

    let names = [];
    try {
      names = (await onListModels?.()) ?? [];
    } catch (error) {
      console.error("获取模型列表失败:", error);
      names = [];
    } finally {
      loadingModels = false;
    }

    let catchUp = null;
    if (protocol !== "doubao" && onCatchUpPreview) {
      try {
        catchUp = await Promise.race([
          onCatchUpPreview(),
          new Promise((resolve) => window.setTimeout(() => resolve(null), 1500)),
        ]);
      } catch (error) {
        console.error("计算补课量失败:", error);
      }
    }

    const mark = (active) => (active ? "✓ " : "");
    const doubaoItems = [
      {
        label: `${mark(protocol === "doubao" && doubaoMode === "fast")}豆包 · 快速（响应快）`,
        action: () => void applyProvider("doubao", "fast"),
      },
      {
        label: `${mark(protocol === "doubao" && doubaoMode === "expert")}豆包 · 专家（深度思考）`,
        action: () => void applyProvider("doubao", "expert"),
      },
      {
        label: `${mark(protocol === "doubao_work")}豆包 · 云电脑（云端 Linux）`,
        title: "由豆包工作 Agent 在云端沙箱执行，不调用 NibChat 本地工具和本地记忆",
        action: () => {
          void applyProvider("doubao_work", null).then(() => openWorkModelMenu());
        },
      },
    ];

    if (catchUp?.messages) {
      const tail = catchUp.omitted ? "，更早的省略" : "";
      doubaoItems.push({
        label: `　将补同步 ${catchUp.messages} 条（约 ${formatCount(catchUp.chars)} 字${tail}）`,
        title: catchUp.fresh
          ? "这个会话还没跟豆包同步过，切换后会把上面的历史一次性发过去"
          : "切到豆包后会把错过的对话补发过去",
        disabled: true,
      });
    }
    doubaoItems.push({ separator: true });

    const reset = () => thinkingToggle.setAttribute("aria-expanded", "false");

    const modelItems = names.map((name) => ({
      label: name,
      checked: protocol === "openai" && name === modelName,
      action: () => {
        reset();
        void applyModel(name).then(() => openEffortMenu());
      },
    }));

    const items = names.length
      ? [...doubaoItems, ...modelItems]
      : [
          ...doubaoItems,
          { label: "没有获取到 OpenAI 模型", disabled: true },
          {
            label: modelName ? `仅调整推理强度（${modelName}）` : "仅调整推理强度",
            action: () => openEffortMenu(),
          },
        ];

    showContextMenu(rect.left, rect.top - 8, items, {
      placement: "above",
      searchable: names.length > 8,
    });
    window.addEventListener("pointerdown", reset, { once: true });
  }

  thinkingToggle.addEventListener("click", () => {
    if (thinkingToggle.getAttribute("aria-expanded") === "true") {
      thinkingToggle.setAttribute("aria-expanded", "false");
      closeContextMenu();
      return;
    }
    if (protocol === "doubao_work") {
      void openWorkModelMenu();
      return;
    }
    void openModelMenu();
  });

  function setReasoningEffort(value) {
    effort = value || "off";
    renderEffort();
  }

  function setModel(name) {
    modelName = name || "";
    renderEffort();
  }

  window.addEventListener("nibchat:work-selection-changed", () => {
    if (protocol === "doubao_work") renderEffort();
  });
  quotaEl?.addEventListener("click", () => {
    if (protocol === "doubao_work") void refreshWorkQuota({ force: true }).catch(() => {});
  });
  void loadWorkModels().catch(() => {});
  renderEffort();
  autosize();

  return {
    reset,
    clearText,
    focus: () => input.focus(),
    setText,
    setBusy,
    setReasoningEffort,
    setModel,
    setProvider,
    getText: () => input.value,
  };
}
