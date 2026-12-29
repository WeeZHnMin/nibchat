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
import { initPromptSettings } from "./settings/prompt-settings";
import { initMemorySettings } from "./settings/memory-settings";
import { initSkillsSettings } from "./settings/skills-settings";
import { initModelSettings } from "./settings/model-settings";
import { initDoubaoSettings } from "./settings/doubao-settings";
import { initAccountSettings } from "./settings/account-settings";
import { KnowledgeView } from "./settings/knowledge-view";
import { initDoubaoMemorySettings } from "./settings/doubao-memory-settings";
import { initAccountInvite } from "./chat/account-invite";
import { initSettings } from "./settings/settings";
import { initTranslate } from "./translate/view";
import { initTranslateHistory } from "./translate/history-view";
import { captureScreenshot } from "./chat/screenshot";
import { renderShell } from "./app/shell";
import { attachMessageVersions, openInlineEditor } from "./chat/chat";
import { ChatView, ViewManager } from "./app/views";
import { initWindowControls } from "./app/window-controls";
import { matchesAccelerator } from "./ui/shortcut-recorder";

renderShell();

installGlobalContextMenuGuard((target) => Boolean(target.closest("input, textarea")));

const manager = new ViewManager({
  conversation: document.querySelector("#conversation"),
  composer: document.querySelector("#composer"),
});
/// 豆包会话走远端、本地改了远端还是旧的，所以不提供编辑入口。
function editsEnabled() {
  const protocol = history.providerOf(history.currentId).protocol;
  return protocol !== "doubao" && protocol !== "doubao_work";
}

function switchVersion(messageId, versionIndex) {
  void runner
    .switchMessageVersion({
      messageId,
      versionIndex,
      conversationId: history.currentId,
    })
    .then(() => {
      const element = document.querySelector(
        `.message--user[data-message-id="${messageId}"]`,
      );
      if (element) void attachMessageVersions(element, messageId, switchVersion);
    });
}

function renderMessage(message, options = {}) {
  return appendMessage(message, {
    onResend: (text) => composer.setText(text),
    onEdit: editsEnabled()
      ? ({ element, message: target, text }) => {
          const id = element.dataset.messageId || target.id;
          if (!id) return;
          openInlineEditor(element, text, async (next, extraParts) => {
            await runner.editMessage({
              messageId: id,
              text: next,
              conversationId: history.currentId,
              extraParts,
            });
            void attachMessageVersions(element, id, switchVersion);
          });
        }
      : null,
    onSwitchVersion: switchVersion,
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
    const previous = history.providerOf(history.currentId).protocol;
    const crossingWork = Boolean(history.currentId)
      && ((previous === "doubao_work") !== (provider.protocol === "doubao_work"));
    if (crossingWork) resetChat();
    void history
      .setProvider({ ...provider, conversationId: crossingWork ? null : history.currentId })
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
const knowledge = new KnowledgeView({
  name: "knowledge",
  manager,
  element: document.querySelector("#knowledge-view"),
  initialFocus: document.querySelector("#kb-search"),
  returnFocus: document.querySelector("#message-input"),
});
const translate = initTranslate(manager);
const translateHistory = initTranslateHistory(manager);
// 历史是独立一页，不是塞在翻译页里的一块。
translate.onOpenHistory = () => manager.open(translateHistory);
// 翻译历史的「返回」要回到翻译页，而不是直接落回对话页。
translateHistory.returnTo(translate);
translateHistory.onPick((row) => translate.fill(row));
manager
  .register(history)
  .register(settings)
  .register(knowledge)
  .register(translate)
  .register(translateHistory);
manager.setBaseline(
  new ChatView({
    name: "chat",

    onEscape: () => {
      // 藏到托盘，而不是最小化到任务栏——和关闭按钮的处理保持一致。
      // 输入框和附件留在 DOM 里，重新弹出后草稿原样还在。
      if (window.__TAURI_INTERNALS__) void invoke("hide_to_tray").catch(() => {});
      return true;
    },
  }),
);
modelSettings = initModelSettings({
  onReasoningChange: (effort) => composer.setReasoningEffort(effort),
  onModelChange: (name) => composer.setModel(name),
});
initDoubaoSettings();
const accountSettings = initAccountSettings({ onOpenKnowledge: () => manager.open(knowledge) });
initDoubaoMemorySettings();
initMcpSettings();
initWorkspaceSettings();
initPromptSettings();
initMemorySettings();
initSkillsSettings();
initApprovalDialog();
initRiskBanner();
initPermissionToggle();
initSkillToggle();
initWorkspaceToggle();
initAccountInvite({ manager, settings, accountSettings });

document.addEventListener("keydown", (event) => manager.handleKeyDown(event), true);

// 新建对话 / 查看历史只在窗口聚焦时生效：Ctrl+N、Ctrl+M 这类组合
// 注册不成全局热键（系统层面已被别的程序占用），所以走窗口内的键盘事件。
let localShortcuts = { newChat: "", history: "" };
if (window.__TAURI_INTERNALS__) {
  void invoke("get_shortcuts")
    .then((saved) => {
      localShortcuts = { newChat: saved?.newChat ?? "", history: saved?.history ?? "" };
    })
    .catch(() => {});
  window.addEventListener("nibchat:local-shortcuts", (event) => {
    const saved = event.detail ?? {};
    localShortcuts = { newChat: saved.newChat ?? "", history: saved.history ?? "" };
  });
  document.addEventListener("keydown", (event) => {
    if (event.isComposing || event.defaultPrevented) return;
    if (document.querySelector(".image-lightbox")) return;
    if (matchesAccelerator(event, localShortcuts.newChat)) {
      event.preventDefault();
      startNewChat();
      return;
    }
    if (matchesAccelerator(event, localShortcuts.history)) {
      event.preventDefault();
      manager.open(history);
    }
  });
}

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
  focusInputWhenReady();
}

/// 把光标放进输入框。窗口刚从托盘/任务栏被 Rust 唤起时，WebView 往往还没
/// 拿到系统焦点，立刻 focus 会失效；这里在几个短延时后各补一次。
function focusInputWhenReady() {
  composer.focus();
  for (const delay of [40, 120, 300]) {
    window.setTimeout(() => composer.focus(), delay);
  }
}

window.addEventListener("nibchat:reload-conversation", () => {
  void history.reload();
});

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

  // 显示/隐藏窗口：窗口从托盘弹出时回到聊天界面，并把光标放到输入框。
  void listen("shortcut:chat", () => {
    manager.closeActive();
    focusInputWhenReady();
  });

  // 翻译快捷键当开关用：payload 是按下时窗口是否已可见。
  void listen("shortcut:translate", (event) => {
    if (event.payload === false) {
      manager.open(translate);
      translate.focusSource();
      return;
    }
    if (translate.isOpen) {
      void invoke("hide_to_tray").catch(() => {});
      return;
    }
    manager.open(translate);
    translate.focusSource();
  });

  // 双击 Ctrl：开翻译页、填进去、直接翻译。
  void listen("translate://quick-text", async (event) => {
    const text = String(event.payload ?? "").trim();
    if (!text) return;
    manager.open(translate);
    await translate.quickTranslateText(text);
  });

  // 截图翻译：快捷键进来时 NibChat 本来就在后台，不用把它排除出画面。
  void listen("shortcut:screenshot", async () => {
    const file = await captureScreenshot(false);
    if (!file) return;
    // 截图开始时窗口可能在托盘或任务栏后面：先把它提到前台，再切到翻译页。
    await invoke("show_window").catch(() => {});
    manager.open(translate);
    await translate.quickTranslateImage(file);
  });
}

void history.loadLatest();
