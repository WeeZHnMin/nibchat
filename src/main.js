import "katex/dist/katex.min.css";
import "highlight.js/styles/github-dark.css";
import { listen } from "@tauri-apps/api/event";
import { getCurrentWindow } from "@tauri-apps/api/window";
import "./styles/styles.css";
import "./styles/messages.css";
import { invoke } from "@tauri-apps/api/core";
import { appendMessage, clearConversation, createAssistantStream } from "./chat/chat";
import { initTheme } from "./app/theme";
import { initApprovalDialog } from "./chat/approval-dialog";
import { initRiskBanner } from "./chat/risk-banner";
import { initPermissionToggle } from "./chat/permission-toggle";
import { initSkillToggle, syncSkillVisibility } from "./chat/skill-toggle";
import { initWorkspaceToggle } from "./chat/workspace-toggle";
import { initComposer } from "./chat/composer";
import { installGlobalContextMenuGuard } from "./ui/context-menu";
import { createConversationRunner } from "./chat/conversation";
import { initHistory } from "./chat/history";
import { initMcpSettings } from "./settings/mcp-settings";
import { initWorkspaceSettings } from "./settings/workspace-settings";
import { initModelSettings } from "./settings/model-settings";
import { initDoubaoSettings } from "./settings/doubao-settings";
import { initSettings } from "./settings/settings";
import { initTranslate } from "./translate/view";
import { initTranslateHistory } from "./translate/history-view";
import { renderShell } from "./app/shell";
import { ChatView, ViewManager } from "./app/views";
import { initWindowControls } from "./app/window-controls";

renderShell();

installGlobalContextMenuGuard((target) => Boolean(target.closest("input, textarea")));

const manager = new ViewManager({
  conversation: document.querySelector("#conversation"),
  composer: document.querySelector("#composer"),
});
function renderMessage(message, options = {}) {
  return appendMessage(message, {
    onResend: (text) => composer.setText(text),
    ...options,
  });
}

let modelSettings = null;
const composer = initComposer({
  appendMessage: renderMessage,
  onStop: () => runner.stop(),
  onReasoningChange: (effort) => modelSettings?.setReasoningEffort(effort),
  onModelChange: (name) => modelSettings?.setActiveModel(name),
  onListModels: () => invoke("list_saved_models"),

  onProviderChange: (provider) => {
    syncSkillVisibility(provider.protocol);
    void history
      .setProvider({ ...provider, conversationId: history.currentId })
      .catch((error) => console.error("切换协议失败:", error));
  },

  onCatchUpPreview: async () => {
    const id = history.currentId;
    if (!id) return null;
    return invoke("doubao_catch_up_preview", { conversationId: id });
  },
});
let runningQuery = () => false;
const history = initHistory(manager, {
  appendMessage: renderMessage,
  clearConversation,
  conversationElement: document.querySelector("#conversation"),

  isRunning: (id) => Boolean(runningQuery(id)),
});
const runner = createConversationRunner({
  history,
  getConversationId: () => history.currentId,
  getContainer: () => document.querySelector("#conversation"),
  onBusyChange: (busy) => composer.setBusy(busy),

  onRunningChange: () => void history.refresh(),

  // 第三轮回复后模型会回填一个正式标题，这里把它同步到历史列表和顶栏。
  onTitleReady: (conversationId, title) => history.applyTitle(conversationId, title),

  onPendingSettled: (entries) => {
    for (const entry of entries) {
      entry.rendered?.markUndelivered?.((text) => void sendText(text));
    }
  },
});

runningQuery = (id) => runner.isRunning(id);

// 让窗口跟随系统深浅色（WebView2 在这里默认报 light）。
void initTheme();

void invoke("get_model_config")
  .then((view) => {
    const provider = { protocol: view.protocol, mode: view.doubao?.mode ?? "fast" };
    composer.setProvider(provider);
    history.setDraftProvider(provider);
    syncSkillVisibility(provider.protocol);
  })
  .catch(() => {});

async function sendText(text) {
  if (!text) return;
  const message = { role: "user", parts: [{ type: "text", text }] };
  renderMessage(message);
  await runner.send(message);
}

history.onEnter = (conversationId) => {
  runner.switchTo(conversationId);
  const provider = history.providerOf(conversationId);
  composer.setProvider(provider);
  history.setDraftProvider(provider);
  syncSkillVisibility(provider.protocol);
};
const settings = initSettings(manager);
const translate = initTranslate(manager);
const translateHistory = initTranslateHistory(manager);
// 历史是独立一页，不是塞在翻译页里的一块。
translate.onOpenHistory = () => manager.open(translateHistory);
translateHistory.onPick((row) => translate.fill(row));
manager
  .register(history)
  .register(settings)
  .register(translate)
  .register(translateHistory);
manager.setBaseline(
  new ChatView({
    name: "chat",

    onEscape: () => {
      if (composer.hasInput()) {
        composer.reset();
        composer.focus();
        return true;
      }
      // 藏到托盘，而不是最小化到任务栏——和关闭按钮的处理保持一致。
      if (window.__TAURI_INTERNALS__) void invoke("hide_to_tray");
      return true;
    },
  }),
);
modelSettings = initModelSettings({
  onReasoningChange: (effort) => composer.setReasoningEffort(effort),
  onModelChange: (name) => composer.setModel(name),
});
initDoubaoSettings();
initMcpSettings();
initWorkspaceSettings();
initApprovalDialog();
initRiskBanner();
initPermissionToggle();
initSkillToggle();
initWorkspaceToggle();

document.addEventListener("keydown", (event) => manager.handleKeyDown(event), true);

function resetChat() {
  runner.leave();
  history.newChat();
  composer.reset();
}

initWindowControls({
  onNewChat: startNewChat,
});

function startNewChat() {
  resetChat();
  manager.closeActive();
  composer.focus();
}

window.addEventListener("nibchat:send", async (event) => {
  const { message, rendered } = event.detail;
  if (!window.__TAURI_INTERNALS__) {
    void history.record(message);
    return;
  }

  if (runner.hasActiveStream()) {
    const queued = await runner.queueDuringStream(message, rendered);
    if (queued) return;
  }
  void runner.send(message, rendered);
});

window.nibChat = {
  appendMessage(message) {
    const rendered = renderMessage(message);
    void history.record(message);
    return rendered;
  },
  createAssistantStream() {
    const stream = createAssistantStream();
    return {
      element: stream.element,
      push: (chunk) => stream.push(chunk),
      fail: (error) => stream.fail(error),
      done() {
        const text = stream.done();
        void history.record({ role: "assistant", parts: [{ type: "markdown", text }] });
        return text;
      },
    };
  },
  clearConversation: resetChat,
};

if (window.__TAURI_INTERNALS__) {
  void listen("shortcut:new-chat", startNewChat);
  void listen("shortcut:history", () => manager.open(history));
// 翻译快捷键当开关用，和 Ctrl+Shift+V 一个手感。
//
// 可见性必须在这里判断：Rust 那边先 show 再交给前端决定，用户会看到
// 窗口闪一下就消失。所以 Rust 只负责广播，显示还是收起由这里定。
void listen("shortcut:translate", async () => {
  if (!window.__TAURI_INTERNALS__) return;
  const win = getCurrentWindow();
  const visible = await win.isVisible().catch(() => true);

  if (!visible) {
    await win.show().catch(() => {});
    await win.setFocus().catch(() => {});
    manager.open(translate);
    return;
  }

  if (translate.isOpen) {
    void invoke("hide_to_tray");
    return;
  }
  manager.open(translate);
});
// 从翻译窗口退回来时，把光标放回输入框。
void listen("main://focus-input", () => composer.focus());
}

if (new URLSearchParams(window.location.search).has("demo")) {
  import("./app/demo").then(({ loadDemo }) => loadDemo(renderMessage));
} else {
  void history.loadLatest();
}
