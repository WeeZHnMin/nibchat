import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { createAssistantStream, rerenderMessageParts } from "./chat";
import { currentImageModel, currentOpenAiSkill, currentSkill } from "./skill-toggle";
import { currentWorkSelection, refreshWorkQuota } from "./work-selection";

export function createConversationRunner({
  history,
  getConversationId,
  onBusyChange,
  onPendingSettled,
  onRunningChange,
  getContainer,
  onTitleReady,
}) {
  const running = new Map();
  // 已经生成过正式标题的会话，避免重复请求模型。
  const titled = new Set();

  let activeId = null;

  function isTauri() {
    return Boolean(window.__TAURI_INTERNALS__);
  }

  function current() {
    return activeId ? running.get(activeId) ?? null : null;
  }

  /// 到第三轮回复完成时，用当前协议的模型给会话起个正式标题。
  /// 失败就静默跳过——标题只是锦上添花，不该打扰用户。
  async function maybeGenerateTitle(conversationId) {
    if (!conversationId || titled.has(conversationId) || !isTauri()) return;
    try {
      const messages = await invoke("load_messages", { conversationId });
      const rounds = messages.filter((item) => item.role === "assistant").length;
      if (rounds < 3) return;
      titled.add(conversationId);
      const title = await invoke("generate_conversation_title", { conversationId });
      onTitleReady?.(conversationId, title);
    } catch (error) {
      console.error("生成会话标题失败:", error);
    }
  }

  function summarize(message) {
    const parts = message?.parts ?? [];
    const text = parts.find((part) => part.type === "text")?.text ?? "";
    const firstLine = text.trim().split("\n")[0].slice(0, 32);
    if (firstLine) return firstLine;
    const image = parts.find((part) => part.type === "image");
    return image ? "图片" : "新对话";
  }

  async function ensureConversation(message) {
    const existing = getConversationId();
    if (existing) return existing;

    const provider = history.providerOf();
    const created = await invoke("create_conversation", {
      title: summarize(message),
      protocol: provider.protocol,
      doubaoMode: provider.mode,
    });
    history.adoptConversation(created.id);
    return created.id;
  }

  function updateBusy(conversationId) {
    if (conversationId !== activeId) return;
    const entry = running.get(conversationId);
    onBusyChange?.(Boolean(entry), entry?.streamId ?? null);
  }

  async function persistSplit(stream, parts, interleaved = [], pinnedId = null) {
    const segments = stream?.segments;
    if (!segments || segments.length <= 1 || !interleaved.length) {
      await history.record({ role: "assistant", parts }, pinnedId);
      return;
    }
    for (const [index, segment] of segments.entries()) {
      if (segment.length) {
        await history.record({ role: "assistant", parts: segment }, pinnedId);
      }
      const entry = interleaved[index];
      if (entry?.accepted) {
        await history.record(entry.message, pinnedId);
      }
    }
  }

  async function send(message, rendered) {
    if (!isTauri()) return;
    const conversationId = getConversationId();

    const entry = conversationId ? running.get(conversationId) : null;
    if (entry) {
      entry.pending.push({ message, rendered });
      return;
    }
    rendered?.markAccepted?.();
    await run(message, null, rendered);
  }

  // entry 必须由调用方传进来：finish/fail 会先把 running 里的条目删掉，
  // 再从 running 里查就永远查不到，队列也就永远发不出去。
  async function drainQueue(conversationId, entry) {
    if (!entry) return;
    while (entry.pending.length) {
      const next = entry.pending.shift();
      running.delete(conversationId);
      next.rendered?.markAccepted?.();
      await run(next.message, conversationId, next.rendered ?? null);
    }
  }

  async function run(message, pinnedId = null, rendered = null, { persist = true } = {}) {
    let conversationId;
    try {
      conversationId = pinnedId ?? (await ensureConversation(message));

      if (persist) {
        const stored = await history.record(message, conversationId);
        // 落库后才有 id：回填到 DOM，编辑时靠它定位。
        if (stored?.id && rendered?.element) {
          rendered.element.dataset.messageId = stored.id;
        }
      }
    } catch (error) {
      console.error("Unable to store user message:", error);
      return;
    }

    if (!activeId || activeId === conversationId) activeId = conversationId;
    const visible = conversationId === activeId;

    const protocol = history.providerOf(conversationId).protocol;
    const stream = createAssistantStream({ detached: !visible });

    const interleaved = [];
    let resolveDone;
    const done = new Promise((resolve) => {
      resolveDone = resolve;
    });
    const entry = { stream, streamId: null, pending: [], stop: null, interleaved, done };
    running.set(conversationId, entry);
    onRunningChange?.(conversationId, true);
    let streamId = null;
    let settled = false;
    const earlyEvents = [];

    const unlisten = [];
    const cleanup = () => {
      for (const off of unlisten) {
        try {
          off();
        } catch (error) {
          console.error("Failed to unlisten:", error);
        }
      }
      unlisten.length = 0;
      if (streamId) void invoke("cancel_stream", { streamId }).catch(() => {});
    };

    const finish = (options) => {
      if (settled) return;
      settled = true;
      cleanup();
      stream.done(options);
      const parts = stream.parts;
      if (protocol === "doubao_work") void refreshWorkQuota({ force: true }).catch(() => {});
      if (running.get(conversationId) === entry) {
        running.delete(conversationId);
        onRunningChange?.(conversationId, false);
      }

      if (!stream.isMounted) stream.dispose?.();
      updateBusy(conversationId);

      onPendingSettled?.(interleaved.filter((entry) => !entry.accepted));
      const persist = parts.length
        ? persistSplit(stream, parts, interleaved, conversationId).then(() => {
            maybeGenerateTitle(conversationId);
            if (protocol !== "doubao_work") {
              void invoke("schedule_chat_recall_summary", { conversationId }).catch(() => {});
            }
          })
        : Promise.resolve();
      void persist.finally(() => {
        resolveDone();
        drainQueue(conversationId, entry);
      });
    };

    const fail = (message) => {
      if (settled) return;
      settled = true;
      // 先取内容再 fail：出错不该把已经收到的正文、已下载的图片和歌曲一起丢掉。
      const parts = stream.parts;
      cleanup();
      stream.fail(new Error(message));
      if (protocol === "doubao_work") void refreshWorkQuota({ force: true }).catch(() => {});
      if (running.get(conversationId) === entry) {
        running.delete(conversationId);
        onRunningChange?.(conversationId, false);
      }
      if (!stream.isMounted) stream.dispose?.();
      updateBusy(conversationId);
      onPendingSettled?.(interleaved.filter((item) => !item.accepted));
      const persist = parts.length
        ? persistSplit(stream, parts, interleaved, conversationId).catch((error) =>
            console.error("保存失败消息时出错:", error),
          )
        : Promise.resolve();
      void persist.finally(() => {
        resolveDone();
        drainQueue(conversationId, entry);
      });
    };

    async function onStreamEvent(type, handler) {
      unlisten.push(
        await listen(type, (event) => {
          const payload = event.payload;
          if (streamId === null) {
            earlyEvents.push({ handler, payload });
            return;
          }
          if (settled || payload?.streamId !== streamId) return;
          handler(payload);
        }),
      );
    }

    await onStreamEvent("chat://reasoning", (payload) => {
      stream.pushReasoning(payload.text);
    });
    await onStreamEvent("chat://citations", (payload) => {
      stream.pushCitations(payload.sources);
    });
    await onStreamEvent("chat://image", (payload) => {
      stream.pushImage(payload);
    });
    await onStreamEvent("chat://music", (payload) => {
      stream.pushMusic(payload);
    });
    await onStreamEvent("chat://tool-call", (payload) => {
      stream.showToolCall(payload);
      const name = payload.name;
      if (name === "add_mcp_server" || name === "remove_mcp_server") {
        window.dispatchEvent(new CustomEvent("nibchat:mcp-changed"));
      }
    });
    await onStreamEvent("chat://input-accepted", () => {
      const queued = interleaved.find((item) => !item.accepted);
      if (!queued) return;
      queued.accepted = true;
      queued.rendered?.markAccepted?.();
    });
    await onStreamEvent("chat://delta", (payload) => {
      stream.push(payload.text);
    });
    await onStreamEvent("chat://done", () => {
      finish();
    });
    await onStreamEvent("chat://error", (payload) => {
      fail(payload.message);
    });
    await onStreamEvent("chat://work-block", (payload) => {
      stream.pushWorkBlock(payload.block);
    });

    try {
      const command = protocol === "doubao_work"
        ? "doubao_work_send_chat"
        : protocol === "doubao"
          ? "doubao_send_chat"
          : "send_chat";
      const args = { conversationId };
      if (command === "doubao_work_send_chat") {
        const choice = currentWorkSelection();
        args.modelKey = choice.key;
        args.reasoningEffort = choice.effortLevel;
      }
      if (command === "send_chat") {
        const openaiSkill = currentOpenAiSkill();
        if (openaiSkill) args.skill = openaiSkill;
      }
      // 技能只在豆包链路有意义；OpenAI 链路没有这个概念。
      if (command === "doubao_send_chat") {
        const skill = currentSkill();
        if (skill != null) args.skill = skill;
        const imageModel = currentImageModel();
        if (imageModel) args.imageModel = imageModel;
        // 先把占位卡片摆出来：图片要 20 多秒才有回推，音乐要一分多钟，
        // 这段空窗里界面什么都不显示会让人以为没发出去。
        if (skill === 3) stream.pushSkillPlaceholder("image");
        else if (skill === 9) stream.pushSkillPlaceholder("music");
      }
      streamId = await invoke(command, args);
    } catch (error) {
      fail(String(error));
      return;
    }
    entry.streamId = streamId;
    for (const { handler, payload } of earlyEvents.splice(0)) {
      if (settled) break;
      if (payload?.streamId !== streamId) continue;
      handler(payload);
    }
    if (settled) {
      void invoke("cancel_stream", { streamId }).catch(() => {});
      return;
    }
    entry.stop = () => {
      // 只是叫停：不再从后端 drain 新内容，但保留监听，等后端的 done 统一收尾，
      // 这样停止时后端补写的说明和已收到的正文都能落进这一条消息里。
      void invoke("cancel_stream", { streamId }).catch(() => {});
    };
    updateBusy(conversationId);
  }

  /// 模型干活期间用户发话：打断当前回合，等它收尾后立刻发这条。
  ///
  /// 不走后端 QueuedInput——回合结束时 drop_stream 会连它一起清掉，消息就丢了。
  /// 放进 entry.pending，finish() 里的 drainQueue 会接手。
  async function queueDuringStream(message, rendered) {
    const entry = current();
    if (!entry || !isTauri()) return false;
    const text = (message.parts ?? [])
      .filter((part) => ["text", "markdown"].includes(part.type))
      .map((part) => part.text ?? "")
      .join("\n\n")
      .trim();
    if (!text) return false;

    entry.pending.push({ message, rendered });
    rendered?.markQueued?.();
    // 工具循环在每个调用前检查 is_active，这里停下来就不用等工具跑完。
    entry.stop?.();
    return true;
  }

  /// 停掉正在生成的回合，等它把回答落库。
  ///
  /// 切版本/编辑都要先走这一步：否则生成中的回答会在切换之后才写进数据库，
  /// 挂到错误的版本下面。
  async function waitIdle(conversationId) {
    const entry = conversationId
      ? running.get(conversationId)
      : current();
    if (!entry) return;
    entry.stop?.();
    await entry.done;
  }

  /// 编辑一条用户消息：更新内容、删掉它之后的旧回答、用新内容重新生成。
  async function editMessage({ messageId, text, conversationId, extraParts = [] }) {
    await waitIdle(conversationId);
    // 原有附件原样保留，编辑时新加的接在后面。
    const existing = await invoke("load_message", { messageId }).catch(() => null);
    const attachments = (existing || []).filter(
      (part) => part.type !== "text" && part.type !== "markdown",
    );
    const parts = [{ type: "text", text }, ...attachments, ...extraParts];
    // 后端自己会归档当前版本并清掉它之后的旧回答，这里只同步界面。
    await invoke("edit_user_message", { messageId, parts });
    const element = clearAfter(messageId);
    if (element) rerenderMessageParts(element, parts);
    await sendExisting({ role: "user", parts }, conversationId);
  }

  /// 切到这条消息的另一个版本：换内容、换回答，不重新生成。
  async function switchMessageVersion({ messageId, versionIndex, conversationId }) {
    await waitIdle(conversationId);
    await invoke("switch_message_version", { messageId, versionIndex });
    window.dispatchEvent(new CustomEvent("nibchat:reload-conversation"));
  }

  /// 删掉界面里这条消息之后的元素，返回它自己。
  function clearAfter(messageId) {
    const container = getContainer?.();
    if (!container) return null;
    const target = container.querySelector(`[data-message-id="${messageId}"]`);
    if (!target) return null;
    let node = target.nextElementSibling;
    while (node) {
      const next = node.nextElementSibling;
      node.remove();
      node = next;
    }
    return target;
  }

  /// 用户消息按纯文本渲染，和 appendMessage 保持一致。
  /// 只改文字节点，附件缩略图/卡片保持原样。


  /// 库里已经有这条消息，不重复落库，只发起一次生成。
  async function sendExisting(message, conversationId) {
    await run(message, conversationId, null, { persist: false });
  }

  function stop() {
    current()?.stop?.();
  }

  function switchTo(conversationId) {
    const previous = activeId;
    if (previous === conversationId) return previous;

    const leaving = previous ? running.get(previous) : null;
    if (leaving) leaving.stream?.unmount?.();

    activeId = conversationId;

    const entering = conversationId ? running.get(conversationId) : null;
    if (entering) entering.stream?.mount?.(getContainer?.());

    updateBusy(conversationId);
    return previous;
  }

  function leave() {
    const previous = activeId;
    const leaving = previous ? running.get(previous) : null;
    if (leaving) leaving.stream?.unmount?.();
    activeId = null;
    onBusyChange?.(false, null);
  }

  return {
    send,
    queueDuringStream,
    editMessage,
    switchMessageVersion,
    stop,
    leave,
    switchTo,

    get isBusy() {
      return Boolean(current());
    },

    hasActiveStream() {
      const entry = current();
      return Boolean(entry?.streamId && !entry.stream?.isFinished);
    },

    isRunning(conversationId) {
      return running.has(conversationId);
    },

    runningIds() {
      return [...running.keys()];
    },
  };
}
