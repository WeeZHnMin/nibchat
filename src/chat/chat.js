import { copyText } from "../ui/clipboard";
import { invoke } from "@tauri-apps/api/core";
import { buildAttachmentPart } from "./attachments";
import { pixelsToFile } from "./screenshot";
import { showContextMenu } from "../ui/context-menu";
import { domSelectionText, expandRangeForMath, renderMarkdown } from "../render/markdown";
import { renderCitationsPart, renderImagePart, renderMusicPart } from "../render/media";
import {
  createReasoningBlock,
  createToolBlock,
  createWorkOperationBlock,
  messageText,
  normalizeParts,
  normalizeWorkParts,
  renderWorkArtifactBlock,
  renderWorkElapsedBlock,
  renderPart,
} from "./render";

function getConversation() {
  return document.querySelector("#conversation");
}

/// 把视口滚到某条消息的位置，留 24px 上边距。
///
/// 每段回答只在第一次渲染时调一次：之后无论怎么吐字都不跟随，
/// 用户自己往下滚才看得到后面的内容。
function scrollToAnchor(element, behavior = "smooth") {
  requestAnimationFrame(() => {
    const conversation = getConversation();
    if (!conversation || !element) return;
    const delta =
      element.getBoundingClientRect().top - conversation.getBoundingClientRect().top;
    const target = Math.max(0, conversation.scrollTop + delta - 24);
    conversation.scrollTo({ top: target, behavior });
  });
}

/// 空对话时显示品牌字标，一旦有消息就藏起来。
/// 以「除空状态外还有没有子节点」为准，不依赖调用顺序。
function syncEmptyState() {
  const state = document.querySelector("#empty-state");
  if (!state) return;
  const conversation = getConversation();
  state.hidden = Array.from(conversation.children).some(
    (element) => element !== state,
  );
}

function scrollToBottom(behavior = "smooth") {
  const conversation = getConversation();
  conversation.scrollTo({ top: conversation.scrollHeight, behavior });
}


function attachMessageMenu(element, message, extraItems = []) {
  element.addEventListener("contextmenu", (event) => {
    if (event.target.closest(".code-block, .image-preview-button, img, a, .file-card, .citation-card")) {
      return;
    }
    event.preventDefault();
    const sel = window.getSelection();
    let selection = "";
    if (sel && !sel.isCollapsed && sel.rangeCount) {
      selection = domSelectionText(expandRangeForMath(sel.getRangeAt(0)).cloneContents()).trim();
    }
    const text = selection || messageText(message);
    showContextMenu(event.clientX, event.clientY, [
      selection ? { label: "复制选中内容", action: () => copyText(selection) } : null,
      text ? { label: "复制整条消息", action: () => copyText(text) } : null,
      ...extraItems,
    ]);
  });
}

/// 用户消息气泡下方的操作条：复制 + 编辑（+ 版本导航）。
function createEditBar({ onCopy, onEdit, onVersionStep }) {
  const bar = document.createElement("div");
  bar.className = "message-actions";

  const add = (label, path, handler) => {
    const button = document.createElement("button");
    button.type = "button";
    button.className = "message-action";
    button.title = label;
    button.setAttribute("aria-label", label);
    button.innerHTML = `<svg viewBox="0 0 24 24" aria-hidden="true" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round">${path}</svg>`;
    button.addEventListener("click", (event) => {
      event.stopPropagation();
      handler();
    });
    bar.append(button);
  };

  if (onCopy) {
    add("复制", '<rect x="9" y="9" width="11" height="11" rx="2.5" /><path d="M6 15H5a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h8a2 2 0 0 1 2 2v1" />', onCopy);
  }
  add("编辑", '<path d="M4 20h4l10-10a2.5 2.5 0 0 0-3.5-3.5L4.5 16.5 4 20Z" />', onEdit);
  return bar;
}

/// 挂上版本导航 ‹ n/m ›。版本只有一版时不显示。
async function attachVersionNav(element, messageId, onSwitch) {
  let total = 1;
  let current = 1;
  try {
    [total, current] = await invoke("get_message_versions", { messageId });
  } catch {
    return;
  }
  const bar = element.querySelector(".message-actions");
  if (!bar) return;
  if (total <= 1) {
    bar.querySelector(".message-versions")?.remove();
    return;
  }
  bar.querySelector(".message-versions")?.remove();

  const nav = document.createElement("span");
  nav.className = "message-versions";
  const prev = document.createElement("button");
  prev.type = "button";
  prev.className = "message-version-step";
  prev.textContent = "‹";
  prev.title = "上一版";
  const label = document.createElement("span");
  label.className = "message-version-label";
  label.textContent = `${current} / ${total}`;
  const next = document.createElement("button");
  next.type = "button";
  next.className = "message-version-step";
  next.textContent = "›";
  next.title = "下一版";

  const step = async (delta) => {
    const target = Math.min(total, Math.max(1, current + delta));
    if (target === current) return;
    await onSwitch?.(messageId, target);
  };
  prev.addEventListener("click", (event) => {
    event.stopPropagation();
    void step(-1);
  });
  next.addEventListener("click", (event) => {
    event.stopPropagation();
    void step(1);
  });
  nav.append(prev, label, next);
  bar.append(nav);
}

/// 把消息正文换成编辑框。取消原样还原，发送交给调用方。
export function attachMessageVersions(element, messageId, onSwitch) {
  return attachVersionNav(element, messageId, onSwitch);
}

export function openInlineEditor(element, initialText, onSend) {
  if (element.dataset.editing === "1") return;
  const content = element.querySelector(".message-content");
  if (!content) return;
  element.dataset.editing = "1";
  content.style.display = "none";

  const box = document.createElement("div");
  box.className = "message-editor";

  const input = document.createElement("textarea");
  input.className = "message-editor-input";
  input.value = initialText;
  input.rows = 1;

  const files = document.createElement("input");
  files.type = "file";
  files.multiple = true;
  files.hidden = true;
  files.addEventListener("change", () => {
    const picked = [...files.files];
    files.value = "";
    if (picked.length) void addFiles(picked);
  });

  const chips = document.createElement("div");
  chips.className = "message-editor-files";
  chips.hidden = true;

  const footer = document.createElement("div");
  footer.className = "message-editor-footer";

  const attach = document.createElement("button");
  attach.type = "button";
  attach.className = "message-editor-attach";
  attach.title = "上传文件或图片";
  attach.setAttribute("aria-label", "上传文件或图片");
  attach.innerHTML =
    '<svg viewBox="0 0 24 24" aria-hidden="true" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><path d="M21 11.5 12.5 20a5.5 5.5 0 0 1-7.8-7.8l8.5-8.5a3.7 3.7 0 0 1 5.2 5.2l-8.5 8.5a1.8 1.8 0 0 1-2.6-2.6l7.8-7.8" /></svg>';
  attach.addEventListener("click", () => files.click());

  const cancel = document.createElement("button");
  cancel.type = "button";
  cancel.className = "message-editor-cancel";
  cancel.textContent = "取消";

  const send = document.createElement("button");
  send.type = "button";
  send.className = "message-editor-send";
  send.textContent = "发送";

  const editorFiles = [];

  const renderChips = () => {
    chips.replaceChildren();
    chips.hidden = editorFiles.length === 0;
    for (const [index, entry] of editorFiles.entries()) {
      const chip = document.createElement("span");
      chip.className = "message-editor-file";
      const name = document.createElement("span");
      name.className = "message-editor-file-name";
      name.textContent = entry.part.name || "文件";
      const remove = document.createElement("button");
      remove.type = "button";
      remove.className = "message-editor-file-remove";
      remove.title = "移除";
      remove.setAttribute("aria-label", `移除 ${entry.part.name || "文件"}`);
      remove.textContent = "×";
      remove.addEventListener("click", () => {
        editorFiles.splice(index, 1);
        renderChips();
      });
      chip.append(name, remove);
      chips.append(chip);
    }
  };

  const addFiles = async (picked) => {
    for (const file of picked) {
      try {
        const part = await buildAttachmentPart(file);
        editorFiles.push({ part });
      } catch (error) {
        console.error("读取附件失败:", error);
      }
    }
    renderChips();
    grow();
  };

  const close = () => {
    box.remove();
    content.style.display = "";
    delete element.dataset.editing;
  };

  const commit = async () => {
    const text = input.value.trim();
    if (!text) {
      input.focus();
      return;
    }
    send.disabled = true;
    try {
      await onSend(text, editorFiles.map((entry) => entry.part));
      close();
    } catch (error) {
      send.disabled = false;
      console.error("编辑发送失败:", error);
    }
  };

  const grow = () => {
    input.style.height = "auto";
    input.style.height = `${input.scrollHeight}px`;
  };

  // WebView2 不给原生右键菜单，补一套和聊天输入框一致的复制/粘贴。
  input.addEventListener("contextmenu", (event) => {
    event.preventDefault();
    const selected = input.value.slice(
      input.selectionStart ?? 0,
      input.selectionEnd ?? 0,
    );
    const paste = async () => {
      const text = await invoke("read_clipboard_text").catch(() => "");
      if (!text) return;
      const start = input.selectionStart ?? input.value.length;
      const end = input.selectionEnd ?? start;
      input.setRangeText(text, start, end, "end");
      input.dispatchEvent(new Event("input", { bubbles: true }));
      input.focus();
    };
    const items = [];
    if (selected) items.push({ label: "复制", action: () => void copyText(selected) });
    items.push({ label: "粘贴", action: () => void paste() });
    if (input.value) {
      items.push({ label: "全选", action: () => input.select() });
      items.push({
        label: "清空",
        action: () => {
          input.value = "";
          input.dispatchEvent(new Event("input", { bubbles: true }));
          input.focus();
        },
      });
    }
    showContextMenu(event.clientX, event.clientY, items);
  });

  // 和输入框一致：剪贴板里有图/文件就贴成附件，没有图就正常粘文字。
  input.addEventListener("paste", async (event) => {
    const items = [...(event.clipboardData?.items ?? [])];
    const pasted = items
      .filter((item) => item.kind === "file")
      .map((item) => item.getAsFile())
      .filter(Boolean);
    if (pasted.length) {
      event.preventDefault();
      await addFiles(
        pasted.map((file, index) =>
          file.name && file.name !== "image.png"
            ? file
            : new File([file], `pasted-${Date.now()}-${index}.png`, {
                type: file.type || "image/png",
              }),
        ),
      );
      return;
    }
    if (!window.__TAURI_INTERNALS__) return;
    const hasImage = await invoke("clipboard_has_image").catch(() => false);
    if (!hasImage) return;
    event.preventDefault();
    try {
      const shot = await invoke("read_clipboard_image");
      const file = await pixelsToFile(shot, `pasted-${Date.now()}.png`);
      if (file) await addFiles([file]);
    } catch {}
  });

  cancel.addEventListener("click", close);
  send.addEventListener("click", () => void commit());
  input.addEventListener("input", grow);
  input.addEventListener("keydown", (event) => {
    // Enter 发送、Shift+Enter 换行；输入法选词时的回车要放过。
    if (event.key !== "Enter" || event.shiftKey || event.isComposing) return;
    event.preventDefault();
    void commit();
  });

  footer.append(attach, cancel, send);
  box.append(input, chips, footer, files);
  element.append(box);
  requestAnimationFrame(() => {
    input.focus();
    input.setSelectionRange(input.value.length, input.value.length);
    grow();
  });
}

/// 用新的 parts 重画一条已存在消息的正文（编辑后同步界面用）。
export function rerenderMessageParts(element, parts) {
  const content = element.querySelector(".message-content");
  if (!content) return;
  if (Array.isArray(parts)) element.dataset.messageText = messageText({ parts });
  content.replaceChildren();
  let tools = null;
  for (const part of parts) {
    if (part.type === "tool") {
      if (!tools) {
        tools = document.createElement("div");
        tools.className = "tool-group";
        content.append(tools);
      }
      const block = createToolBlock();
      block.describe(part.server || "mcp", part.name || "tool");
      block.setArguments(part.arguments);
      block.setResult(part.result, part.error);
      tools.append(block.element);
      continue;
    }
    tools = null;
    const rendered = renderPart(part, "user");
    if (rendered) content.append(rendered);
  }
}

export function appendMessage(
  message,
  {
    onResend,
    onEdit,
    onSwitchVersion,
    pending = false,
    detached = false,
    scroll = true,
  } = {},
) {
  const role = message.role === "user" ? "user" : "assistant";
  const element = document.createElement("article");
  element.className = `message message--${role}`;
  if (message.id) element.dataset.messageId = message.id;
  if (pending) element.classList.add("message--pending");
  const previous = getConversation().lastElementChild;
  if (role === "user" && previous?.classList.contains("message--user")) {
    element.classList.add("message--followup");
  }
  const content = document.createElement("div");
  content.className = "message-content";
  let tools = null;
  for (const part of normalizeWorkParts(normalizeParts(message))) {
    if (part.type === "tool") {
      if (!tools) {
        tools = document.createElement("div");
        tools.className = "tool-group";
        content.append(tools);
      }
      const block = createToolBlock();
      block.describe(part.server || "mcp", part.name || "tool");
      block.setArguments(part.arguments);
      block.setResult(part.result, part.error);
      tools.append(block.element);
      continue;
    }
    tools = null;
    const rendered = renderPart(part, role);
    if (rendered) content.append(rendered);
  }
  element.append(content);
  const text = messageText(message);
  element.dataset.messageText = text;
  const extraItems = [];
  if (role === "user" && onResend && text) {
    extraItems.push({ separator: true }, { label: "重新发送", action: () => onResend(text) });
  }
  attachMessageMenu(element, message, extraItems);

  if (role === "user" && onEdit && text) {
    element.append(
      createEditBar({
        onCopy: () => copyText(element.dataset.messageText ?? text),
        onEdit: () =>
          onEdit({ element, message, text: element.dataset.messageText ?? text }),
      }),
    );
    if (message.id) void attachVersionNav(element, message.id, onSwitchVersion);
  }

  if (!detached) {
    getConversation().append(element);
    syncEmptyState();
    if (scroll) scrollToBottom();
  }
  return {
    element,
    content,

    markAccepted() {
      element.classList.remove("message--pending", "message--queued");
    },

    /// 已进入后端队列，等模型下一轮读取。
    markQueued() {
      element.classList.add("message--queued");
    },

    markUndelivered(onResend) {
      element.classList.remove("message--pending");
      element.classList.add("message--undelivered");
      const badge = document.createElement("button");
      badge.type = "button";
      badge.className = "undelivered-badge";
      badge.title = "这条消息没有被模型读到，点击重新发送";
      badge.setAttribute("aria-label", "消息未送达，点击重新发送");
      badge.textContent = "!";
      badge.addEventListener("click", () => {
        element.remove();
        onResend?.(messageText(message));
      });
      element.append(badge);
    },
  };
}

function timelineToParts(entries) {
  return entries
    .map((entry) => {
      if (entry.kind === "text") {
        return entry.text.trim() ? { type: "markdown", text: entry.text } : null;
      }
      if (entry.kind === "reasoning") {
        return entry.text.trim()
          ? { type: "reasoning", text: entry.text, seconds: entry.seconds }
          : null;
      }
      if (entry.kind === "citations") {
        return entry.sources.length ? { type: "citations", sources: entry.sources } : null;
      }
      if (entry.kind === "image") {
        // 占位帧只是过程状态，别落库：重开历史时看到一张「正在生成」的卡片没意义。
        if (entry.part.pending) return null;
        // 落到 parts 里的是快照：本地 base64（有的话）+ 远端地址都留着，
        // 这样重开历史时即使签名 URL 过期，data 还能显示。
        return { ...entry.part };
      }
      if (entry.kind === "music") {
        // 占位帧同理：只是过程状态，不落库。
        if (entry.part.pending) return null;
        // 只留本地路径和元数据；音频字节不落 parts，重开时按 path 直接播。
        return { ...entry.part };
      }
      if (
        entry.kind === "work-operation"
        || entry.kind === "work-elapsed"
        || entry.kind === "work-artifact"
      ) {
        return { type: entry.kind, ...entry.block };
      }
      return { type: "tool", ...entry.record };
    })
    .filter(Boolean);
}

export function createAssistantStream({ detached = false } = {}) {
  let frame = 0;
  let lastRenderAt = 0;
  let lastRenderCost = 0;
  let textDirty = false;
  let reasoningDirty = false;
  let finished = false;
  let anchored = false;
  let { element, content } = appendMessage({ role: "assistant", parts: [] }, { detached });
  element.classList.add("is-streaming");

  const placeholder = document.createElement("div");
  placeholder.className = "thinking-placeholder";
  placeholder.textContent = "正在思考…";
  content.append(placeholder);
  const showPlaceholder = () => {
    placeholder.hidden = false;
  };
  const hidePlaceholder = () => {
    placeholder.hidden = true;
  };

  const timeline = [];
  const toolSeq = { value: 0 };
  const toolIndex = new Map();
  const workIndex = new Map();
  /// 生成出来的图片：key -> { element, part }。同一张图会来两次事件
  /// （先是远端 URL，后是本地 base64），靠这个索引原地更新而不是再插一张。
  const imageIndex = new Map();
const musicIndex = new Map();
  let reasoningEntry = null;
  let textEntry = null;
  let pendingCitations = [];

  const finishedSegments = [];

  const roots = [element];
  let mounted = !detached;

  function mount(container) {
    if (mounted || !container) return;
    for (const node of roots) container.append(node);
    mounted = true;
  }

  function unmount() {
    for (const node of roots) node.remove();
    mounted = false;
  }

  function dispose() {
    cancelPending();
    for (const node of roots) node.remove();
    roots.length = 0;
    mounted = false;
  }

  function split() {
    if (finished) return null;
    settleText();
    closeReasoning();
    reasoningEntry = null;
    cancelPending();
    const parts = timelineToParts(timeline);
    timeline.length = 0;
    toolIndex.clear();
    element.classList.remove("is-streaming");
    if (parts.length) {
      finishedSegments.push(parts);
    } else {
      element.remove();
      roots.splice(roots.indexOf(element), 1);
    }
    ({ element, content } = appendMessage({ role: "assistant", parts: [] }, { detached: !mounted }));
    element.classList.add("is-streaming");
    roots.push(element);
    if (mounted) {
      getConversation().append(element);
      syncEmptyState();
    }
    return element;
  }

  function newTextEntry() {
    const markdown = document.createElement("div");
    markdown.className = "markdown-body";
    content.append(markdown);
    const entry = { kind: "text", element: markdown, text: "" };
    timeline.push(entry);
    return entry;
  }

  function closeTextEntry() {
    if (!textEntry) return;
    const entry = textEntry;
    textEntry = null;
    textDirty = false;
    entry.element.replaceChildren(renderMarkdown(entry.text, { enhance: true }));
  }

  function settleText() {
    closeTextEntry();
  }

  function reasoningChunk(chunk) {
    hidePlaceholder();
    closeTextEntry();
    if (!reasoningEntry) {
      const block = createReasoningBlock();
      content.append(block.element);
      const entry = {
        kind: "reasoning",
        element: block.element,
        block,
        text: "",
        startedAt: performance.now(),
        seconds: null,
      };
      block.element.addEventListener("toggle", () => {
        if (block.element.open && reasoningEntry === entry) {
          reasoningDirty = true;
          queueRender();
        }
      });
      reasoningEntry = entry;
      timeline.push(reasoningEntry);
    }
    reasoningEntry.text += chunk;
    reasoningDirty = true;
    queueRender();
  }

  function textChunk(chunk) {
    hidePlaceholder();
    closeReasoning();
    reasoningEntry = null;
    if (!textEntry) textEntry = newTextEntry();
    textEntry.text += chunk;
    textDirty = true;
    queueRender();
  }

  function pushWorkBlock(block) {
    if (finished || !block?.id) return;
    const insertWorkEntry = (element, entry) => {
      const answer = content.querySelector(".markdown-body");
      if (answer) content.insertBefore(element, answer);
      else content.append(element);
      const answerIndex = timeline.findIndex((item) => item.kind === "text");
      if (answerIndex >= 0) timeline.splice(answerIndex, 0, entry);
      else timeline.push(entry);
    };
    if (block.kind === "text") {
      hidePlaceholder();
      closeReasoning();
      reasoningEntry = null;
      if (!textEntry) textEntry = newTextEntry();
      textEntry.text = block.text || "";
      textDirty = true;
      queueRender();
      return;
    }
    if (block.kind === "operation") {
      hidePlaceholder();
      const existing = workIndex.get(block.id);
      if (existing) {
        existing.block = block;
        existing.handle.update(block);
        return;
      }
      const handle = createWorkOperationBlock(block);
      const entry = {
        kind: "work-operation",
        block,
        element: handle.element,
        handle,
      };
      workIndex.set(block.id, entry);
      insertWorkEntry(handle.element, entry);
      return;
    }
    if (block.kind === "elapsed") {
      hidePlaceholder();
      const existing = workIndex.get(block.id);
      if (existing) {
        existing.block = block;
        const next = renderWorkElapsedBlock(block);
        existing.element.replaceWith(next);
        existing.element = next;
        return;
      }
      const element = renderWorkElapsedBlock(block);
      const entry = { kind: "work-elapsed", block, element };
      workIndex.set(block.id, entry);
      insertWorkEntry(element, entry);
      return;
    }
    if (block.kind === "artifact") {
      hidePlaceholder();
      if (workIndex.has(block.id)) return;
      const element = renderWorkArtifactBlock(block);
      if (!element) return;
      const entry = { kind: "work-artifact", block, element };
      workIndex.set(block.id, entry);
      insertWorkEntry(element, entry);
    }
  }

  function closeReasoning() {
    if (!reasoningEntry || reasoningEntry.seconds !== null) return;
    reasoningEntry.block.setText(reasoningEntry.text);
    reasoningDirty = false;
    reasoningEntry.seconds = reasoningEntry.startedAt
      ? Math.max(1, Math.round((performance.now() - reasoningEntry.startedAt) / 1000))
      : null;
    reasoningEntry.block.finish(reasoningEntry.seconds);
  }

  function rememberCitations(sources) {
    if (!Array.isArray(sources) || !sources.length) return;
    for (const source of sources) {
      if (!source?.url) continue;
      if (pendingCitations.some((item) => item.url === source.url)) continue;
      pendingCitations.push(source);
    }
  }

  function attachCitations() {
    if (!pendingCitations.length) return;
    const section = renderCitationsPart({ type: "citations", sources: pendingCitations });
    content.append(section);
    timeline.push({ kind: "citations", element: section, sources: pendingCitations });
    pendingCitations = [];
  }

  /// 豆包生成 / 编辑出来的图片。
  ///
  /// 后端下载到本地后一次性把 base64 推过来；下载失败时 `failed` 为 true、`data` 为空，
  /// 界面显示占位符。刻意不在 UI 里暴露 CDN 的签名地址。
  /// 用户选了技能、消息刚发出去时，先在本地插一张占位卡片。
  ///
  /// 不等服务端：图片要 20 多秒才开始回推，音乐要一分多钟。这段空窗里
  /// 界面上什么都没有，用户会以为没发出去。真内容到达后由
  /// rememberImage / rememberMusic 认领这张卡片，就地换成真卡片。
  let skillSlot = null;

  function pushSkillPlaceholder(kind) {
    if (finished || skillSlot) return;

    const part =
      kind === "image"
        ? {
            type: "image",
            key: "__pending_image__",
            data: "",
            path: "",
            name: "图片",
            alt: "正在生成",
            width: 0,
            height: 0,
            originWidth: 0,
            originHeight: 0,
            pending: true,
            failed: false,
            error: "",
          }
        : {
            type: "music",
            videoId: "",
            title: "",
            lyric: "",
            cover: "",
            path: "",
            absPath: "",
            duration: 0,
            pending: true,
            failed: false,
            error: "",
          };

    const element = kind === "image" ? renderImagePart(part) : renderMusicPart(part);
    closeReasoning();
    settleText();
    reasoningEntry = null;
    hidePlaceholder();
    content.append(element);
    timeline.push({ kind, element, part });
    skillSlot = { kind, element, part };
  }

  function rememberImage(payload) {
    // 第一张真图：吃掉本地占位，就地换掉，别再多插一张。
    if (skillSlot?.kind === "image") {
      const slot = skillSlot;
      skillSlot = null;
      Object.assign(slot.part, {
        key: payload.key || slot.part.key,
        data: payload.data || "",
        path: payload.path || "",
        width: payload.width || slot.part.width,
        height: payload.height || slot.part.height,
        originWidth: payload.originWidth || slot.part.originWidth,
        originHeight: payload.originHeight || slot.part.originHeight,
        pending: Boolean(payload.pending),
        failed: Boolean(payload.failed),
        error: payload.error || "",
      });
      const next = renderImagePart(slot.part);
      slot.element.replaceWith(next);
      slot.element = next;
      const entry = timeline.find(
        (item) => item.kind === "image" && item.part === slot.part,
      );
      if (entry) entry.element = next;
      if (payload.key) imageIndex.set(payload.key, { element: next, part: slot.part });
      return;
    }

    const key = payload?.key || (payload?.data ? payload.data.slice(0, 32) : "");
    if (!key) return;

    const existing = imageIndex.get(key);
    if (existing) {
      // 同一张图重复下发：原地更新，不要再插一张。
      existing.part.data = payload.data || existing.part.data;
      existing.part.path = payload.path || existing.part.path;
      existing.part.width = payload.width || existing.part.width;
      existing.part.height = payload.height || existing.part.height;
      existing.part.originWidth = payload.originWidth || existing.part.originWidth;
      existing.part.originHeight = payload.originHeight || existing.part.originHeight;
      existing.part.pending = Boolean(payload.pending);
      existing.part.failed = Boolean(payload.failed);
      existing.part.error = payload.error || "";
      const next = renderImagePart(existing.part);
      existing.element.replaceWith(next);
      existing.element = next;
      const entry = timeline.find(
        (item) => item.kind === "image" && item.part === existing.part,
      );
      if (entry) entry.element = next;
      return;
    }

    closeReasoning();
    settleText();
    reasoningEntry = null;

    const tail = key.split("/").pop() || "image";
    const part = {
      type: "image",
      key,
      data: payload.data || "",
      path: payload.path || "",
      name: `豆包生成-${tail}`,
      alt: "豆包生成的图片",
      width: payload.width || 0,
      height: payload.height || 0,
      // 服务端声明的原图尺寸；比实际大说明我们只拿到了缩略图。
      originWidth: payload.originWidth || 0,
      originHeight: payload.originHeight || 0,
      // 还在生成：先画占位卡片，图到了再原地替换。
      pending: Boolean(payload.pending),
      failed: Boolean(payload.failed),
      error: payload.error || "",
    };
    const figure = renderImagePart(part);
    hidePlaceholder();
    content.append(figure);
    timeline.push({ kind: "image", element: figure, part });
    imageIndex.set(key, { element: figure, part });
  }

  /// 豆包生成的歌曲。
  ///
  /// 后端会在多个时间点推同一个 part：先是只有标题（占位）、再补歌词和封面、
  /// 最后带本地路径。所以 key 用歌名——首帧往往还没有 videoId。
  function rememberMusic(payload) {
    // 第一首真歌：吃掉本地占位。之后同一首的多次推送走 musicIndex。
    if (skillSlot?.kind === "music") {
      const slot = skillSlot;
      skillSlot = null;
      Object.assign(slot.part, {
        videoId: payload.videoId || "",
        title: payload.title || "未命名",
        lyric: payload.lyric || "",
        cover: payload.cover || "",
        path: payload.path || "",
        absPath: payload.absPath || "",
        duration: payload.duration || 0,
        pending: Boolean(payload.pending),
        failed: Boolean(payload.failed),
        error: payload.error || "",
      });
      const next = renderMusicPart(slot.part);
      slot.element.replaceWith(next);
      slot.element = next;
      const entry = timeline.find(
        (item) => item.kind === "music" && item.part === slot.part,
      );
      if (entry) entry.element = next;
      const slotKey = payload.title || payload.videoId;
      if (slotKey) musicIndex.set(slotKey, { element: next, part: slot.part });
      return;
    }

    const key = payload?.title || payload?.videoId;
    if (!key) return;

    const existing = musicIndex.get(key);
    if (existing) {
      existing.part.videoId = payload.videoId || existing.part.videoId;
      existing.part.lyric = payload.lyric || existing.part.lyric;
      existing.part.duration = payload.duration || existing.part.duration;
      existing.part.path = payload.path || existing.part.path;
      existing.part.absPath = payload.absPath || existing.part.absPath;
      existing.part.cover = payload.cover || existing.part.cover;
      existing.part.failed = Boolean(payload.failed);
      existing.part.error = payload.error || "";
      const next = renderMusicPart(existing.part);
      existing.element.replaceWith(next);
      existing.element = next;
      const entry = timeline.find(
        (item) => item.kind === "music" && item.part === existing.part,
      );
      if (entry) entry.element = next;
      return;
    }

    closeReasoning();
    settleText();
    reasoningEntry = null;

    const part = {
      type: "music",
      // 首帧常常还没有 videoId，先留空，后续推送再补。
      videoId: payload.videoId || "",
      title: payload.title || "未命名",
      lyric: payload.lyric || "",
      cover: payload.cover || "",
      path: payload.path || "",
      // 播放要用绝对路径（convertFileSrc 只认绝对路径）。
      absPath: payload.absPath || "",
      duration: payload.duration || 0,
      failed: Boolean(payload.failed),
      error: payload.error || "",
    };
    const card = renderMusicPart(part);
    hidePlaceholder();
    content.append(card);
    timeline.push({ kind: "music", element: card, part });
    musicIndex.set(key, { element: card, part });
  }

  function rememberToolCall(payload) {
    const key = payload.id || `tool_${toolSeq.value++}`;
    const existing = toolIndex.get(key);
    if (existing) {
      if (payload.arguments) existing.setArguments(payload.arguments);
      if (payload.phase === "done") {
        existing.setResult(payload.result, payload.error);
        showPlaceholder();
      } else if (payload.result) existing.setProgress(payload.result);
      return;
    }
    closeReasoning();
    settleText();
    reasoningEntry = null;

    const block = createToolBlock();
    block.describe(payload.server, payload.name);
    block.setArguments(payload.arguments);
    if (payload.phase === "done") block.setResult(payload.result, payload.error);
    else if (payload.result) block.setProgress(payload.result);
    hidePlaceholder();
    content.append(block.element);
    timeline.push({ kind: "tool", element: block.element, record: block.record });
    toolIndex.set(key, block);
  }

  const render = (enhance) => {
    if (reasoningEntry && reasoningDirty) {
      reasoningDirty = false;
      if (reasoningEntry.element.open) reasoningEntry.block.setText(reasoningEntry.text);
    }
    for (const entry of timeline) {
      if (entry.kind !== "text") continue;
      if (!enhance && entry !== textEntry) continue;
      if (!enhance && !textDirty) continue;
      entry.element.replaceChildren(renderMarkdown(entry.text, { enhance }));
    }
    textDirty = false;
    // 只在第一次渲染时把回答的开头对齐进视口，之后不再跟随。
    // 长回答逐字吐的过程中每帧都滚会把视线一直拽在底部，想往回看根本看不了；
    // 用户自己往下滚才能看到后面的内容。
    if (!anchored) {
      anchored = true;
      // 必须用 auto：smooth 会被紧随其后的内容重排打断，滚动根本不会发生。
      scrollToAnchor(element, "auto");
    }
  };

  const cancelPending = () => {
    if (frame) {
      cancelAnimationFrame(frame);
      frame = 0;
    }
  };

  const flush = () => {
    frame = 0;
    if (finished) return;
    if (!textDirty && !reasoningDirty) return;
    const now = performance.now();
    if (now - lastRenderAt < lastRenderCost * 2.5) {
      frame = requestAnimationFrame(flush);
      return;
    }
    lastRenderAt = now;
    render(false);
    const cost = performance.now() - now;
    lastRenderCost = lastRenderCost ? lastRenderCost * 0.7 + cost * 0.3 : cost;
  };

  const queueRender = () => {
    if (finished || frame) return;
    frame = requestAnimationFrame(flush);
  };

  const settledText = () =>
    finishedSegments
      .flat()
      .filter((part) => part.type === "markdown")
      .map((part) => part.text ?? "")
      .join("");

  const answerText = () =>
    settledText() +
    timeline
      .filter((entry) => entry.kind === "text")
      .map((entry) => entry.text)
      .join("");
  const allReasoning = () =>
    timeline
      .filter((entry) => entry.kind === "reasoning")
      .map((entry) => entry.text)
      .join("");
  const allTools = () => timeline.filter((entry) => entry.kind === "tool");

  return {
    element,
    mount,
    unmount,
    dispose,
    get isMounted() {
      return mounted;
    },

    split,
    push(chunk) {
      if (finished || !chunk) return;
      textChunk(chunk);
    },
    pushReasoning(chunk) {
      if (finished || !chunk) return;
      reasoningChunk(chunk);
    },
    pushWorkBlock,
    pushCitations(sources) {
      if (finished) return;

      rememberCitations(sources);
    },
    pushSkillPlaceholder,
    pushImage(payload) {
      if (finished) return;

      rememberImage(payload);
    },
    pushMusic(payload) {
      if (finished) return;

      rememberMusic(payload);
    },
    get isFinished() {
      return finished;
    },
    get text() {
      return answerText();
    },
    get reasoning() {
      return allReasoning();
    },
    showToolCall(payload) {
      if (finished) return;
      rememberToolCall(payload);
    },
    get reasoningSeconds() {
      const withSeconds = timeline
        .filter((entry) => entry.kind === "reasoning" && entry.seconds)
        .map((entry) => entry.seconds);
      return withSeconds.length ? withSeconds.reduce((a, b) => a + b, 0) : null;
    },
    get toolCalls() {
      return allTools().map((entry) => entry.element);
    },
    get parts() {
      const merged = [...finishedSegments.flat(), ...timelineToParts(timeline)];
      return merged;
    },
    done({ markInterrupted = false } = {}) {
      if (finished) return answerText();

      hidePlaceholder();
      attachCitations();
      finished = true;
      cancelPending();
      closeReasoning();
      render(true);
      element.classList.remove("is-streaming");
      if (markInterrupted) element.classList.add("message--interrupted");
      // 结束后不滚：视口停在回答开头，想往下看由用户自己滚。
      return answerText();
    },
    fail(error) {
      finished = true;
      hidePlaceholder();
      cancelPending();
      element.classList.remove("is-streaming");
      element.classList.add("message--error");
      content.replaceChildren(renderMarkdown(error?.message || "回复生成失败，请稍后重试。", { enhance: false }));
    },

    get segments() {
      return [...finishedSegments, timelineToParts(timeline)];
    },
  };
}

export function clearConversation() {
  const conversation = getConversation();
  // 只清消息，留住空状态节点，否则品牌字标会跟着被删掉。
  for (const child of [...conversation.children]) {
    if (child.id !== "empty-state") child.remove();
  }
  syncEmptyState();
}
