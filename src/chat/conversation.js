import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { createAssistantStream } from "./chat";

// 豆包不是真流式，一次下发一大段；前端按 20ms/字吐出来才像在打字。
const DOUBAO_CHAR_DELAY_MS = 20;

export function createConversationRunner({
  history,
  getConversationId,
  onBusyChange,
  onQueuedChange,
  onPendingSettled,
  onRunningChange,
  getContainer,
}) {
  const running = new Map();

  let activeId = null;

  function isTauri() {
    return Boolean(window.__TAURI_INTERNALS__);
  }

  function current() {
    return activeId ? running.get(activeId) ?? null : null;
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

  async function send(message) {
    if (!isTauri()) return;
    const conversationId = getConversationId();

    const entry = conversationId ? running.get(conversationId) : null;
    if (entry) {
      entry.pending.push(message);
      if (conversationId === activeId) onQueuedChange?.(entry.pending.length);
      return;
    }
    await run(message);
  }

  async function drainQueue(conversationId) {
    const entry = running.get(conversationId);
    if (!entry || !entry.pending.length) return;
    const next = entry.pending.shift();
    if (conversationId === activeId) onQueuedChange?.(entry.pending.length);
    running.delete(conversationId);
    await run(next, conversationId);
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
        void persistSplit(stream, parts, interleaved, conversationId).then(() =>
          drainQueue(conversationId),
        );
      } else {
        void drainQueue(conversationId);
      }
    };

    const fail = (message) => {
      if (settled) return;
      settled = true;
      cleanup();
      stream.fail(new Error(message));
      if (running.get(conversationId) === entry) {
        running.delete(conversationId);
        onRunningChange?.(conversationId, false);
      }
      if (!stream.isMounted) stream.dispose?.();
      updateBusy(conversationId);
      void drainQueue(conversationId);
    };

    unlisten.push(
      await listen("chat://reasoning", (event) => {
        if (event.payload?.streamId !== streamId) return;
        stream.pushReasoning(event.payload.text);
      }),
    );
    unlisten.push(
      await listen("chat://tool-call", (event) => {
        if (event.payload?.streamId !== streamId) return;
        stream.showToolCall(event.payload);
        const name = event.payload?.name;
        if (name === "add_mcp_server" || name === "remove_mcp_server") {
          window.dispatchEvent(new CustomEvent("litechat:mcp-changed"));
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
      streamId = await invoke(command, { conversationId });
    } catch (error) {
      fail(String(error));
      return;
    }
    if (settled) {
      void invoke("cancel_stream", { streamId }).catch(() => {});
      return;
    }
    entry.streamId = streamId;
    entry.stop = () => finish({ markInterrupted: true });
    updateBusy(conversationId);
  }

  async function queueDuringStream(message, rendered) {
    if (history.providerOf().protocol === "doubao") return false;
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
    onQueuedChange?.(entering?.pending.length ?? 0);
    return previous;
  }

  function leave() {
    const previous = activeId;
    const leaving = previous ? running.get(previous) : null;
    if (leaving) leaving.stream?.unmount?.();
    activeId = null;
    onQueuedChange?.(0);
    onBusyChange?.(false, null);
  }

  async function sendNow(message) {
    if (!isTauri()) return;
    const entry = current();
    if (!entry) {
      await run(message);
      return;
    }
    entry.pending = [message];
    onQueuedChange?.(1);
    entry.stop?.();
  }

  function clearQueue() {
    const entry = current();
    if (entry) entry.pending = [];
    onQueuedChange?.(0);
  }

  return {
    send,
    sendNow,
    queueDuringStream,
    stop,
    leave,
    switchTo,
    clearQueue,

    get isBusy() {
      return Boolean(current());
    },

    hasActiveStream() {
      const entry = current();
      return Boolean(entry?.streamId && !entry.stream?.isFinished);
    },
    get queuedCount() {
      return current()?.pending.length ?? 0;
    },

    isRunning(conversationId) {
      return running.has(conversationId);
    },

    runningIds() {
      return [...running.keys()];
    },
  };
}
