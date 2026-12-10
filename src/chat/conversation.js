import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { createAssistantStream } from "./chat";
import { currentImageModel, currentSkill } from "./skill-toggle";

// 豆包 SSE 是整段推送，需要打字机把文字铺开才不显得突兀。
// 10ms/字 ≈ 100 字/秒，肉眼已经跟不上；再快就只是在空转。
const DOUBAO_CHAR_DELAY_MS = 10;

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
    await run(message);
  }

  // entry 必须由调用方传进来：finish/fail 会先把 running 里的条目删掉，
  // 再从 running 里查就永远查不到，队列也就永远发不出去。
  async function drainQueue(conversationId, entry) {
    if (!entry) return;
    while (entry.pending.length) {
      const next = entry.pending.shift();
      running.delete(conversationId);
      next.rendered?.markAccepted?.();
      await run(next.message, conversationId);
    }
  }

  async function run(message, pinnedId = null) {
    let conversationId;
    try {
      conversationId = pinnedId ?? (await ensureConversation(message));

      await history.record(message, conversationId);
    } catch (error) {
      console.error("Unable to store user message:", error);
      return;
    }

    if (!activeId || activeId === conversationId) activeId = conversationId;
    const visible = conversationId === activeId;

    const protocol = history.providerOf(conversationId).protocol;
    const stream = createAssistantStream({
      detached: !visible,
      charDelayMs: protocol === "doubao" ? DOUBAO_CHAR_DELAY_MS : 0,
    });

    const interleaved = [];
    const entry = { stream, streamId: null, pending: [], stop: null, interleaved };
    running.set(conversationId, entry);
    onRunningChange?.(conversationId, true);
    let streamId = null;
    let settled = false;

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
      if (running.get(conversationId) === entry) {
        running.delete(conversationId);
        onRunningChange?.(conversationId, false);
      }

      if (!stream.isMounted) stream.dispose?.();
      updateBusy(conversationId);

      onPendingSettled?.(interleaved.filter((entry) => !entry.accepted));
      if (parts.length) {
        void persistSplit(stream, parts, interleaved, conversationId)
          .then(() => maybeGenerateTitle(conversationId))
          .finally(() => drainQueue(conversationId, entry));
      } else {
        void drainQueue(conversationId, entry);
      }
    };

    const fail = (message) => {
      if (settled) return;
      settled = true;
      // 先取内容再 fail：出错不该把已经收到的正文、已下载的图片和歌曲一起丢掉。
      const parts = stream.parts;
      cleanup();
      stream.fail(new Error(message));
      if (running.get(conversationId) === entry) {
        running.delete(conversationId);
        onRunningChange?.(conversationId, false);
      }
      if (!stream.isMounted) stream.dispose?.();
      updateBusy(conversationId);
      onPendingSettled?.(interleaved.filter((item) => !item.accepted));
      if (parts.length) {
        void persistSplit(stream, parts, interleaved, conversationId)
          .catch((error) => console.error("保存失败消息时出错:", error))
          .finally(() => drainQueue(conversationId, entry));
      } else {
        void drainQueue(conversationId, entry);
      }
    };

    unlisten.push(
      await listen("chat://reasoning", (event) => {
        if (event.payload?.streamId !== streamId) return;
        stream.pushReasoning(event.payload.text);
      }),
    );
    unlisten.push(
      await listen("chat://citations", (event) => {
        if (event.payload?.streamId !== streamId) return;
        stream.pushCitations(event.payload.sources);
      }),
    );
    // 豆包生成 / 编辑出来的图片。后端已经下载到本地，事件里带的是 base64；
    // 下载失败时带 failed 标记，界面显示占位符。
    unlisten.push(
      await listen("chat://image", (event) => {
        if (event.payload?.streamId !== streamId) return;
        stream.pushImage(event.payload);
      }),
    );
    // 生成歌曲：后端已经下载到本地，事件里带绝对路径，前端用 asset 协议播放。
    unlisten.push(
      await listen("chat://music", (event) => {
        if (event.payload?.streamId !== streamId) return;
        stream.pushMusic(event.payload);
      }),
    );
    unlisten.push(
      await listen("chat://tool-call", (event) => {
        if (event.payload?.streamId !== streamId) return;
        stream.showToolCall(event.payload);
        const name = event.payload?.name;
        if (name === "add_mcp_server" || name === "remove_mcp_server") {
          window.dispatchEvent(new CustomEvent("nibchat:mcp-changed"));
        }
      }),
    );
    unlisten.push(
      await listen("chat://input-accepted", (event) => {
        if (event.payload?.streamId !== streamId) return;
        const entry = interleaved.find((item) => !item.accepted);
        if (!entry) return;
        entry.accepted = true;
        entry.rendered?.markAccepted?.();
      }),
    );
    unlisten.push(
      await listen("chat://delta", (event) => {
        if (event.payload?.streamId !== streamId) return;
        stream.push(event.payload.text);
      }),
    );
    unlisten.push(
      await listen("chat://done", (event) => {
        if (event.payload?.streamId !== streamId) return;
        finish();
      }),
    );
    unlisten.push(
      await listen("chat://error", (event) => {
        if (event.payload?.streamId !== streamId) return;
        fail(event.payload.message);
      }),
    );

    try {
      const command = protocol === "doubao" ? "doubao_send_chat" : "send_chat";
      const args = { conversationId };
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
    if (settled) {
      void invoke("cancel_stream", { streamId }).catch(() => {});
      return;
    }
    entry.streamId = streamId;
    entry.stop = () => {
      // 只是叫停：不再从后端 drain 新内容，但保留监听，等后端的 done 统一收尾，
      // 这样停止时后端补写的说明和已收到的正文都能落进这一条消息里。
      void invoke("cancel_stream", { streamId }).catch(() => {});
    };
    updateBusy(conversationId);
  }

  async function queueDuringStream(message, rendered) {
    const entry = current();
    if (!entry || !isTauri()) return false;
    const text = (message.parts ?? [])
      .filter((part) => ["text", "markdown"].includes(part.type))
      .map((part) => part.text ?? "")
      .join("\n\n")
      .trim();
    if (!text) return false;
    try {
      await invoke("queue_user_input", { streamId: entry.streamId, text });

      entry.stream?.split?.();
      entry.interleaved.push({ message, rendered });
      // 消息已经进了后端队列，等哪一轮开头被取走；先把"待送达"去掉一半的歧义。
      rendered?.markQueued?.();
      return true;
    } catch (error) {
      console.error("Unable to queue message:", error);
      return false;
    }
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
